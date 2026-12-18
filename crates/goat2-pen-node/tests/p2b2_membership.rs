//! P2-2b, membership and the account lane wired together (P2-G hand-offs 1, 8 and 9 and the account steps of P2-B's
//! operations), through the real control socket: nodes run in this process with the membership and account lanes
//! installed the way the wiring installs them (the membership handle set on the account lane before its install, then
//! the account's admission drain and membership hooks set on the membership), and an in-memory dialer stands in for
//! P2-D's sessions (a pipe per session, served by the other node's membership).
//!
//! Covered: an invite join waits for an account admission under way, and the daemon's stop (the join op's context, as
//! in Go) ends that wait with "context canceled"; bound invites made, read, waited on and cancelled through the
//! membership port on P2-B's live invite book; the account fence of a join's mesh replacement; the push revocation of
//! a revoked node and of a leaving node; `lock on` and off on a daemon that honours account state.
#![cfg(unix)]

mod common;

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
    ERR_CONTEXT_CANCELED, MemberDialer, Membership, MembershipLane, MembershipOptions, MeshLink,
    NO_DIALER,
};
use goat2_pen_node::runtime::ports::{AccountGate, LinkDriver, RelayPlan, RelayStartDecision};
use goat2_pen_node::runtime::{Daemon, StopReason};
use goat2_pen_node::{Core, Install, Lane};
use goat2_pen_proto::identity::{PenIdentity, node_id};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::noise::invite_id;
use goat2_pen_proto::tokens::invite::InviteToken;
use goat2_pen_proto::wire::close_code;
use serde_json::{Value, json};

const RELAY: &str = "wss://relay-a.example";

/// Uplinks that do nothing.
struct NoLinks;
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
struct OpenGate;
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

/// The nodes of one test, by node id.
#[derive(Default)]
struct Net {
    nodes: Mutex<HashMap<String, Arc<Membership>>>,
}

impl Net {
    fn get(&self, id: &str) -> Result<Arc<Membership>, LinkError> {
        self.nodes
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(LinkError::closed(close_code::OFFLINE))
    }
}

fn noise_of(core: &Core) -> [u8; 32] {
    b64::decode_key(&core.keys().noise_pub).unwrap()
}

/// P2-D's role over pipes: the other node's membership serves the stream.
struct PipeDialer(Arc<Net>);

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
            Ok(x as MeshLink)
        })
    }
}

/// P2-H's clients, counting what the account fence asks of them.
#[derive(Default)]
struct Clients {
    phone_admits: AtomicUsize,
    room_keys: AtomicUsize,
    temp_web: AtomicUsize,
}

impl ClientHooks for Clients {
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

/// The push revocations a node asked for (device ids per call).
type Revoked = Arc<Mutex<Vec<Vec<String>>>>;

#[derive(Default)]
struct Setup {
    account: bool,
    net: Option<Arc<Net>>,
    clients: Option<Arc<Clients>>,
    revoked: Option<Revoked>,
    honour: bool,
}

struct Node {
    s: Scratch,
    m: MembershipLane,
    a: Option<AccountLane>,
    run: Running,
}

impl Node {
    fn mem(&self) -> Arc<Membership> {
        self.m.node().unwrap()
    }
    fn acct(&self) -> Arc<Account> {
        self.a.as_ref().unwrap().node().unwrap()
    }
    async fn ask(&self, req: Value) -> Value {
        let line = format!(
            "{req}
"
        );
        serde_json::from_slice(&call_verified(&self.s.sock(), line.as_bytes()).await).unwrap()
    }
    async fn token(&self) -> String {
        let r = self.ask(json!({"op": "invite", "ttlMs": 60000})).await;
        r["token"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"))
            .to_owned()
    }
}

/// A node with the lanes of `setup`, wired as the integrator wires them, running until its ready callback.
async fn node(setup: Setup) -> Node {
    let s = scratch(&[RELAY]);
    let m = MembershipLane::new(MembershipOptions {
        dialer: setup
            .net
            .as_ref()
            .map(|n| Arc::new(PipeDialer(Arc::clone(n))) as Arc<dyn MemberDialer>),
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

/// A `join` op sent on its own connection; its answer line when it comes.
fn join_in_background(n: &Node, token: &str) -> tokio::task::JoinHandle<Value> {
    let sock = n.s.sock();
    let line = format!(
        "{}
",
        json!({"op": "join", "token": token})
    );
    tokio::spawn(async move {
        let mut c = Client::verified(&sock).await;
        c.send(line.as_bytes()).await;
        c.json().await
    })
}

/// A quiet window in which `h` must not finish (the join is still waiting).
async fn still_waiting<T>(h: &tokio::task::JoinHandle<T>) {
    // discipline-allow: test-fixed-sleep quiet window of a negative check (the join must still wait), after ready
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !h.is_finished(),
        "the join did not wait for the account admission"
    );
}

/// Hand-off 9 (`ops.go:208-220`, `outgoing.go:16-33`): an invite join started while an account admission is counted
/// waits for it (then goes on to the dial, which fails without P2-D here); a second one, waiting the same way, ends
/// with "context canceled" when its context (the daemon's run context, as Go's join op) ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_join_waits_for_account_admissions_and_its_cancel_ends_the_wait() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let n = node(Setup {
        account: true,
        ..Setup::default()
    })
    .await;
    let token = n.token().await;
    let acct = n.acct();
    let admissions = &acct.shared().admissions;
    admissions.fetch_add(1, Ordering::SeqCst);
    let first = join_in_background(&n, &token);
    until(|| n.mem().joining_out()).await;
    still_waiting(&first).await;
    admissions.fetch_sub(1, Ordering::SeqCst);
    let r = tokio::time::timeout(WAIT, first).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": NO_DIALER}));
    assert!(!n.mem().joining_out());

    admissions.fetch_add(1, Ordering::SeqCst);
    let second = join_in_background(&n, &token);
    until(|| n.mem().joining_out()).await;
    still_waiting(&second).await;
    n.run.core.stop(StopReason::Signal);
    let r = tokio::time::timeout(WAIT, second).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": ERR_CONTEXT_CANCELED}));
    assert!(
        !n.mem().joining_out(),
        "the joining-out flag outlived the cancel"
    );
    let _ = tokio::time::timeout(WAIT, n.run.task).await;
}

/// Hand-off 1: with the membership port connected the bound lines are served on P2-B's live invite book: the invite is
/// in that book and in offers.json, its status reads it, and a cancel ends its wait through the book's end hook.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_invite_runs_on_the_live_book_through_the_membership_port() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let n = node(Setup {
        account: true,
        ..Setup::default()
    })
    .await;
    let status = n.ask(json!({"op": "status"})).await;
    assert!(
        status["features"].to_string().contains("invite.subject/1"),
        "{status}"
    );
    let j = PenIdentity::generate().unwrap();
    let sub = json!({"signPub": j.sign_pub_b64(), "noisePub": j.noise_pub_b64(), "name": "j"});
    let mut w = Client::verified(&n.s.sock()).await;
    let soon = n.run.core.now_ms() + 600_000;
    let line =
        json!({"op": "invite", "wait": true, "mintId": "m1", "expiresAt": soon, "subject": sub});
    w.send(
        format!(
            "{line}
"
        )
        .as_bytes(),
    )
    .await;
    let first = w.json().await;
    assert_eq!(first["mintId"], "m1", "{first}");
    let id = first["id"].as_str().unwrap().to_owned();
    assert_eq!(n.mem().book().state_of(&id, n.run.core.now_ms()), "live");
    let on_disk = std::fs::read_to_string(n.s.path("offers.json")).unwrap();
    assert!(on_disk.contains(&id), "{on_disk}");
    let st = n.ask(json!({"op": "invite.status", "mintId": "m1"})).await;
    assert_eq!(st["state"], "live", "{st}");
    let c = n.ask(json!({"op": "invite.cancel", "mintId": "m1"})).await;
    assert_eq!(
        c,
        json!({"t": "invite-cancel", "mintId": "m1", "state": "cancelled"})
    );
    assert_eq!(w.json().await, json!({"t": "cancelled"}));
    assert_eq!(
        n.mem().book().state_of(&id, n.run.core.now_ms()),
        "cancelled"
    );
    let st = n.ask(json!({"op": "invite.status", "inviteId": id})).await;
    assert_eq!(st["state"], "cancelled", "{st}");
}

/// `replaceMesh`'s account fence (`ops.go:313-332`): a join that replaced the mesh bumped the account generation once,
/// cleared the phone admissions and the room key and revoked the temporary web sessions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_join_replacement_runs_the_account_fence() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let inviter = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let clients = Arc::new(Clients::default());
    let joiner = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        clients: Some(Arc::clone(&clients)),
        ..Setup::default()
    })
    .await;
    let gen0 = joiner.acct().shared().acct_gen.load(Ordering::SeqCst);
    let token = inviter.token().await;
    let ls = joiner.ask(json!({"op": "join", "token": token})).await;
    assert_eq!(ls["members"].as_array().map(Vec::len), Some(2), "{ls}");
    assert_eq!(
        joiner.acct().shared().acct_gen.load(Ordering::SeqCst),
        gen0 + 1
    );
    assert_eq!(
        (
            clients.phone_admits.load(Ordering::SeqCst),
            clients.room_keys.load(Ordering::SeqCst),
            clients.temp_web.load(Ordering::SeqCst)
        ),
        (1, 1, 1)
    );
}

/// `revoke` (`ops.go:60-63`) revokes the push devices of the revoked node; `leave` (`ops.go:126-137`) those of
/// the leaving node, before its keys go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoke_and_leave_revoke_the_push_devices_of_the_node_that_goes() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let (a_log, b_log) = (Revoked::default(), Revoked::default());
    let a = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        revoked: Some(Arc::clone(&a_log)),
        ..Setup::default()
    })
    .await;
    let b = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        revoked: Some(Arc::clone(&b_log)),
        ..Setup::default()
    })
    .await;
    let c = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    for j in [&b, &c] {
        let token = a.token().await;
        let ls = j.ask(json!({"op": "join", "token": token})).await;
        assert!(ls["members"].as_array().is_some(), "{ls}");
    }
    let c_key = c.run.core.keys().sign_pub.clone();
    let r = a.ask(json!({"op": "revoke", "subject": c_key})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        *a_log.lock().unwrap(),
        vec![vec![c.run.core.keys().node_id.clone()]]
    );
    let r = b.ask(json!({"op": "leave"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        *b_log.lock().unwrap(),
        vec![vec![b.run.core.keys().node_id.clone()]]
    );
    assert!(!b.s.path("identity.json").exists());
}

/// `setLock` (`account.go:375-400`) on a daemon that honours account state: on signs a lock, on again while explicitly
/// locked signs nothing, off unlocks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lock_on_and_off_with_account_state_honoured() {
    let n = node(Setup {
        honour: true,
        ..Setup::default()
    })
    .await;
    let on = n.ask(json!({"op": "lock", "on": true})).await;
    assert_eq!(on["locked"], true, "{on}");
    assert!(n.run.core.view().locked && n.run.core.view().explicit_lock);
    let signed = std::fs::read(n.s.path("mesh.json")).unwrap();
    let again = n.ask(json!({"op": "lock", "on": true})).await;
    assert_eq!(again["locked"], true, "{again}");
    assert_eq!(
        std::fs::read(n.s.path("mesh.json")).unwrap(),
        signed,
        "a second lock on signed a record"
    );
    let off = n.ask(json!({"op": "lock", "on": false})).await;
    assert_eq!(off["locked"], false, "{off}");
    assert!(!n.run.core.view().locked);
}
