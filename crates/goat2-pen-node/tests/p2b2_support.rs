//! Fixtures of the P2-2b membership wiring tests (included with `#[path]` by `p2b2_membership.rs`, `p2b2_review.rs`
//! and `p2b2_review2.rs`): nodes run in this process with the membership and account lanes installed the way the wiring
//! installs them (the membership handle set on the account lane before its install, then the account's admission
//! drain and membership hooks set on the membership), and an in-memory dialer stands in for P2-D's sessions (a pipe per
//! session, served by the other node's membership), with a tap on the joiner's join link that can act on, or hold back,
//! each message.
#![allow(dead_code)]
#![cfg(unix)]

#[path = "common/mod.rs"]
pub mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{LinkError, pipe};
use goat2_pen_node::account::ports::ClientHooks;
use goat2_pen_node::account::{Account, AccountLane, AccountOptions, PushRevoker};
use goat2_pen_node::membership::{
    MemberDialer, Membership, MembershipLane, MembershipOptions, MeshLink, RelayHooks,
};
use goat2_pen_node::runtime::Daemon;
use goat2_pen_node::runtime::ports::{AccountGate, LinkDriver, RelayPlan, RelayStartDecision};
use goat2_pen_node::{Core, Install, Lane};
use goat2_pen_proto::identity::{PenIdentity, node_id};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::noise::invite_id;
use goat2_pen_proto::tokens::invite::InviteToken;
use goat2_pen_proto::wire::close_code;
use serde_json::{Value, json};

pub const RELAY: &str = "wss://relay-a.example";

/// Uplinks that do nothing.
pub struct NoLinks;
impl LinkDriver for NoLinks {
    fn start(&self, _: &Arc<Core>, _: &RelayPlan) {}
    fn stop(&self, _: &Arc<Core>, _: &str) {}
}
impl Lane for NoLinks {
    fn name(&self) -> &'static str {
        "nolinks"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.links(Arc::new(NoLinks))
    }
}

/// The runtime's account gate for a daemon that honours account state without the account lane: uplinks open.
pub struct OpenGate;
impl AccountGate for OpenGate {
    fn relay_start(&self, _: &Core) -> RelayStartDecision {
        RelayStartDecision::Open
    }
    fn reconcile_uplinks(&self) {}
    fn honour_sign_out(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}
impl Lane for OpenGate {
    fn name(&self) -> &'static str {
        "opengate"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.accounts(Arc::new(OpenGate))
    }
}

/// What a test sees of the joiner's join link: every message the joiner sends or receives, by its `t`; the message
/// goes on (or is handed to the joiner) once the future returned ends.
pub type Tap = Arc<dyn Fn(&str) -> BoxFuture<'static, ()> + Send + Sync>;

/// A [`Tap`] that runs `f` on the message `t` and holds nothing back.
pub fn tap_on(t: &'static str, f: impl Fn() + Send + Sync + 'static) -> Tap {
    Arc::new(move |seen: &str| {
        if seen == t {
            f();
        }
        Box::pin(async {})
    })
}

/// The nodes of one test, by node id, and the tap of their join links.
#[derive(Default)]
pub struct Net {
    pub nodes: Mutex<HashMap<String, Arc<Membership>>>,
    pub tap: Mutex<Option<Tap>>,
}

impl Net {
    pub fn get(&self, id: &str) -> Result<Arc<Membership>, LinkError> {
        self.nodes
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(LinkError::closed(close_code::OFFLINE))
    }
}

pub fn noise_of(core: &Core) -> [u8; 32] {
    b64::decode_key(&core.keys().noise_pub).unwrap()
}

/// A join link whose messages go past a [`Tap`] (sent ones before they leave, received ones once taken).
pub struct Tapped(MeshLink, Tap);

impl Tapped {
    fn see(&self, p: &[u8]) -> BoxFuture<'static, ()> {
        if let Ok(v) = serde_json::from_slice::<Value>(p)
            && let Some(t) = v["t"].as_str()
        {
            return (self.1)(t);
        }
        Box::pin(async {})
    }
}

impl goat2_pen_net::conn::Link for Tapped {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            self.see(p).await;
            self.0.send(p).await
        })
    }
    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(async move {
            let p = self.0.recv().await?;
            self.see(&p).await;
            Ok(p)
        })
    }
    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.0.close(code)
    }
}

/// P2-D's role over pipes: the other node's membership serves the stream.
pub struct PipeDialer(Arc<Net>);

impl MemberDialer for PipeDialer {
    fn open_mesh<'a>(
        &'a self,
        core: &'a Arc<Core>,
        m: &'a goat2_pen_proto::mesh::view::Member,
    ) -> BoxFuture<'a, Result<(MeshLink, String), LinkError>> {
        Box::pin(async move {
            let peer = self.0.get(&m.node_id)?;
            let me = noise_of(core);
            let (x, y) = pipe();
            tokio::spawn(async move {
                let y: MeshLink = y;
                peer.serve_mesh(y.as_ref(), &me, None).await;
            });
            Ok((x as MeshLink, RELAY.to_owned()))
        })
    }

    fn open_join<'a>(
        &'a self,
        core: &'a Arc<Core>,
        _id: &'a PenIdentity,
        tok: &'a InviteToken,
        _name: &'a str,
    ) -> BoxFuture<'a, Result<MeshLink, LinkError>> {
        Box::pin(async move {
            let peer = self.0.get(&node_id(&tok.sign_pub))?;
            let me = noise_of(core);
            let invite = invite_id(core.channel(), tok.secret.as_slice());
            peer.join_psk(&invite, &me)
                .ok_or(LinkError::closed(close_code::NOT_ADMITTED))?;
            let (x, y) = pipe();
            tokio::spawn(async move {
                let y: MeshLink = y;
                peer.serve_join(y.as_ref(), &me, &invite).await;
            });
            let x = x as MeshLink;
            Ok(match self.0.tap.lock().unwrap().clone() {
                Some(tap) => Arc::new(Tapped(x, tap)) as MeshLink,
                None => x,
            })
        })
    }
}

/// P2-H's clients, counting what the account fence asks of them.
#[derive(Default)]
pub struct Clients {
    pub phone_admits: AtomicUsize,
    pub room_keys: AtomicUsize,
    pub temp_web: AtomicUsize,
    pub account_verified: AtomicUsize,
}

impl ClientHooks for Clients {
    fn close_account_verified_clients(&self) {
        self.account_verified.fetch_add(1, Ordering::SeqCst);
    }
    fn clear_phone_admits(&self) {
        self.phone_admits.fetch_add(1, Ordering::SeqCst);
    }
    fn clear_room_keys(&self) -> Result<(), String> {
        self.room_keys.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn revoke_all_temp_web(&self, _now_ms: i64) -> Result<usize, String> {
        self.temp_web.fetch_add(1, Ordering::SeqCst);
        Ok(0)
    }
}

impl Clients {
    /// What the fence asked: phone admissions, room keys, temporary web, account-verified browsers.
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.phone_admits.load(Ordering::SeqCst),
            self.room_keys.load(Ordering::SeqCst),
            self.temp_web.load(Ordering::SeqCst),
            self.account_verified.load(Ordering::SeqCst),
        )
    }
}

/// The push revocations a node asked for (device ids per call).
pub type Revoked = Arc<Mutex<Vec<Vec<String>>>>;

#[derive(Default)]
pub struct Setup {
    pub account: bool,
    pub net: Option<Arc<Net>>,
    pub clients: Option<Arc<Clients>>,
    pub revoked: Option<Revoked>,
    pub honour: bool,
    /// The relay knowledge the membership lane asks (config.json's relays when none).
    pub relays: Option<Arc<dyn RelayHooks>>,
}

pub struct Node {
    pub s: Scratch,
    pub m: MembershipLane,
    pub a: Option<AccountLane>,
    pub run: Running,
}

impl Node {
    pub fn mem(&self) -> Arc<Membership> {
        self.m.node().unwrap()
    }
    pub fn acct(&self) -> Arc<Account> {
        self.a.as_ref().unwrap().node().unwrap()
    }
    /// Marks an account deletion as running (or ended) on this node, as `beginAccountDeletion` and its deferred end
    /// do (`account.go:1015-1025`, `:1972`).
    pub fn deleting(&self, on: bool) {
        self.acct().shared().deleting.store(on, Ordering::SeqCst);
    }
    /// A file of this node's home, none when it is missing.
    pub fn file(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.s.path(name)).ok()
    }
    pub fn acct_gen(&self) -> u64 {
        self.acct().shared().acct_gen.load(Ordering::SeqCst)
    }
    pub async fn ask(&self, req: Value) -> Value {
        let line = format!(
            "{req}
"
        );
        serde_json::from_slice(&call_verified(&self.s.sock(), line.as_bytes()).await).unwrap()
    }
    pub async fn token(&self) -> String {
        let r = self.ask(json!({"op": "invite", "ttlMs": 60000})).await;
        r["token"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"))
            .to_owned()
    }
}

/// A node with the lanes of `setup`, wired as the integrator wires them, running until its ready callback.
pub async fn node(setup: Setup) -> Node {
    let s = scratch(&[RELAY]);
    let m = MembershipLane::new(MembershipOptions {
        dialer: setup
            .net
            .as_ref()
            .map(|n| Arc::new(PipeDialer(Arc::clone(n))) as Arc<dyn MemberDialer>),
        relays: setup.relays.clone(),
        push_timeout: Duration::from_secs(5),
        ..MembershipOptions::default()
    });
    let mut aopts = AccountOptions::default();
    if let Some(log) = &setup.revoked {
        let log = Arc::clone(log);
        aopts.local.on_push_revoke = Some(PushRevoker(Arc::new(move |_ctx, _acct, ids| {
            log.lock().unwrap().push(ids);
            Box::pin(async { Ok(()) })
        })));
    }
    let a = setup.account.then(|| AccountLane::new(aopts));
    let mut opts = s.options();
    opts.honour_accounts = setup.honour;
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut d = Daemon::new(opts).unwrap();
    d.install(&m).unwrap();
    d.install(&NoLinks).unwrap();
    let mem = m.node().unwrap();
    if let Some(a) = &a {
        a.hooks().set_membership(Arc::clone(&mem)).unwrap();
        if let Some(c) = &setup.clients {
            a.hooks()
                .set_clients(Arc::clone(c) as Arc<dyn ClientHooks>)
                .unwrap();
        }
        d.install(a).unwrap();
        let acct = a.node().unwrap();
        mem.set_admission_drain(acct.admission_drain()).unwrap();
        mem.set_account_hooks(acct.membership_hooks()).unwrap();
    }
    if setup.honour {
        d.install(&OpenGate).unwrap();
    }
    let core = Arc::clone(d.core());
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    if let Some(n) = &setup.net {
        n.nodes
            .lock()
            .unwrap()
            .insert(core.keys().node_id.clone(), mem);
    }
    Node {
        s,
        m,
        a,
        run: Running { core, task },
    }
}

/// `req` sent on its own connection; its answer line when it comes.
pub fn ask_in_background(n: &Node, req: Value) -> tokio::task::JoinHandle<Value> {
    let sock = n.s.sock();
    let line = format!("{req}\n");
    tokio::spawn(async move {
        let mut c = Client::verified(&sock).await;
        c.send(line.as_bytes()).await;
        c.json().await
    })
}

/// A `join` op sent on its own connection; its answer line when it comes.
pub fn join_in_background(n: &Node, token: &str) -> tokio::task::JoinHandle<Value> {
    ask_in_background(n, json!({"op": "join", "token": token}))
}

/// A quiet window in which `h` (`what`) must not finish: it is still waiting.
pub async fn still_waiting<T>(h: &tokio::task::JoinHandle<T>, what: &str) {
    // discipline-allow: test-fixed-sleep quiet window of a negative check (the op must still wait), after ready
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!h.is_finished(), "{what} did not wait");
}

/// The files a deletion must leave as they were: offers.json, mesh.json and joined.json.
pub fn files(n: &Node) -> [Option<Vec<u8>>; 3] {
    [
        n.file("offers.json"),
        n.file("mesh.json"),
        n.file("joined.json"),
    ]
}

/// The joiner's answer when the inviter closed the join session 4401 (`joinError`, `push.go:317-318`).
pub const REFUSED_4401: &str = "the invite is unknown, expired or already used (4401)";
