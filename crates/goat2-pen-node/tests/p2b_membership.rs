//! P2-B through the real control socket: nodes run in this process with the membership lane installed, and an
//! in-memory dialer stands in for P2-D's sessions (a pipe per session, the responder's admission through the core's
//! gate as the sessions lane registers it, the join PSK checked against the token as the Noise handshake would).
//!
//! Covered: invite (plain, with `wait`), join by token, served join and its push to the other members, rename and
//! push, revoke and its propagation, the admission sweep a revoke causes, a revoked node's push refused; bound-invite
//! lines refused with no effect; D7a: a sync batch that locks the mesh (with a revocation in it) fails the node closed
//! and closes the live session, and an adopt of a locked set does too; the save-failure rule for a merge (kept and
//! published, not acknowledged, then retried) and for a join (the old mesh stays); `lock` and `leave`.
#![cfg(unix)]

mod common;

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{Link, LinkError, pipe};
use goat2_pen_node::membership::{
    LOCK_ON_REFUSED, MemberDialer, Membership, MembershipLane, MembershipOptions, MeshLink,
    NO_RELAYS, STALE_PUSH,
};
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::runtime::{CloseWhy, Live};
use goat2_pen_node::{Core, Install, Lane, StopReason};
use goat2_pen_proto::identity::{PenIdentity, fill_random, node_id};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::lines::{LineReader, Msg, encode_line};
use goat2_pen_proto::mesh::record::{
    Card, Record, RecordFields, TYPE_ADMIT, TYPE_LOCK, TYPE_NAME, TYPE_REVOKE,
};
use goat2_pen_proto::noise::{invite_id, join_psk};
use goat2_pen_proto::tokens::invite::InviteToken;
use goat2_pen_proto::wire::{ChannelTag, close_code};
use goat2_pen_store::mesh_file::{JOINED_FILE, MeshFile};
use serde_json::{Value, json};
use tokio::sync::Notify;

const RELAY: &str = "wss://relay-a.example";

/// Uplinks that do nothing (the gate opens once a node holds an invite or another member).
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

// A held dial: the node, then the notices that it got there and that it may go on.
type Hold = (String, Arc<Notify>, Arc<Notify>);

/// The nodes of one test, by node id.
#[derive(Default)]
struct Net {
    nodes: Mutex<HashMap<String, Arc<Membership>>>,
    /// Mesh sessions dialed.
    dials: AtomicUsize,
    /// Admitted mesh sessions the gate closed.
    sweeps: AtomicUsize,
    /// The node whose next mesh dial first fails it closed (a refused batch arriving meanwhile).
    fail_on_dial: Mutex<Option<String>>,
    /// The node whose next join dial fails it closed.
    fail_on_join: Mutex<Option<String>>,
    /// The node whose next mesh dial waits: it says it got there, then waits for the release.
    hold: Mutex<Option<Hold>>,
    /// The node whose join link holds its first send (the card) until released.
    hold_join_send: Mutex<Option<HoldSend>>,
}

/// A held send: the node, the notices that the send got there and that it may go on, and whether the link was closed.
struct HoldSend {
    node: String,
    reached: Arc<Notify>,
    release: Arc<Notify>,
    closed: Arc<AtomicBool>,
}

/// A link whose first send waits for a release (a send stuck on a slow path).
struct HeldLink {
    inner: MeshLink,
    held: Mutex<Option<(Arc<Notify>, Arc<Notify>)>>,
    closed: Arc<AtomicBool>,
}

impl Link for HeldLink {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            let held = self.held.lock().unwrap().take();
            if let Some((reached, release)) = held {
                reached.notify_one();
                release.notified().await;
            }
            self.inner.send(p).await
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        self.inner.recv()
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.closed.store(true, Ordering::SeqCst);
        self.inner.close(code)
    }
}

impl Net {
    fn get(&self, id: &str) -> Option<Arc<Membership>> {
        self.nodes.lock().unwrap().get(id).cloned()
    }
}

fn noise_of(core: &Core) -> [u8; 32] {
    b64::decode_key(&core.keys().noise_pub).unwrap()
}

/// The dialer of one node: P2-D's role, over pipes.
struct PipeDialer(Arc<Net>);

impl MemberDialer for PipeDialer {
    fn open_mesh<'a>(
        &'a self,
        core: &'a Arc<Core>,
        m: &'a goat2_pen_proto::mesh::view::Member,
    ) -> BoxFuture<'a, Result<(MeshLink, String), LinkError>> {
        Box::pin(async move {
            self.0.dials.fetch_add(1, Ordering::SeqCst);
            let held = {
                let mut h = self.0.hold.lock().unwrap();
                if h.as_ref()
                    .is_some_and(|(n, _, _)| *n == core.keys().node_id)
                {
                    h.take()
                } else {
                    None
                }
            };
            if let Some((_, reached, release)) = held {
                reached.notify_one();
                release.notified().await;
            }
            {
                let mut f = self.0.fail_on_dial.lock().unwrap();
                if f.as_deref() == Some(core.keys().node_id.as_str()) {
                    *f = None;
                    core.enter_fail_closed("a refused batch arrived (test)");
                }
            }
            let peer = self
                .0
                .get(&m.node_id)
                .ok_or(LinkError::closed(close_code::OFFLINE))?;
            let me = noise_of(core);
            let net = Arc::clone(&self.0);
            let me_b64 = core.keys().noise_pub.clone();
            let (x, y) = pipe();
            let deferred = Arc::new(AtomicBool::new(false));
            let d = Arc::clone(&deferred);
            let y2 = Arc::clone(&y);
            // the responder's admission of a kind 0x01 mesh stream: a member, registered with the gate
            let key = peer
                .core()
                .admit(Live {
                    keep: Box::new(move |v| {
                        d.load(Ordering::SeqCst) || v.member_by_noise(&me_b64).is_some()
                    }),
                    close: Box::new(move |_| {
                        net.sweeps.fetch_add(1, Ordering::SeqCst);
                        tokio::spawn(async move { y2.close(close_code::NOT_ADMITTED).await });
                    }),
                })
                .map_err(|_| LinkError::closed(close_code::NOT_ADMITTED))?;
            tokio::spawn(async move {
                let y: MeshLink = y;
                peer.serve_mesh(y.as_ref(), &me, Some(&deferred)).await;
                peer.core().release(key);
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
            {
                let mut f = self.0.fail_on_join.lock().unwrap();
                if f.as_deref() == Some(core.keys().node_id.as_str()) {
                    *f = None;
                    core.enter_fail_closed("a refused batch arrived (test)");
                }
            }
            let inviter = node_id(&tok.sign_pub);
            let peer = self
                .0
                .get(&inviter)
                .ok_or(LinkError::closed(close_code::OFFLINE))?;
            let me = noise_of(core);
            let invite = invite_id(core.channel(), tok.secret.as_slice());
            // the responder's PSK must equal the one the token gives the initiator, or the handshake fails 4400
            let psk = peer
                .join_psk(&invite, &me)
                .ok_or(LinkError::closed(close_code::NOT_ADMITTED))?;
            let want = join_psk(
                core.channel(),
                tok.secret.as_slice(),
                &inviter,
                &tok.noise_pub,
            );
            if *psk != *want {
                return Err(LinkError::closed(close_code::CRYPTO));
            }
            let (x, y) = pipe();
            tokio::spawn(async move {
                let y: MeshLink = y;
                peer.serve_join(y.as_ref(), &me, &invite).await;
            });
            let hold = {
                let mut h = self.0.hold_join_send.lock().unwrap();
                if h.as_ref().is_some_and(|h| h.node == core.keys().node_id) {
                    h.take()
                } else {
                    None
                }
            };
            Ok(match hold {
                Some(h) => Arc::new(HeldLink {
                    inner: x,
                    held: Mutex::new(Some((h.reached, h.release))),
                    closed: h.closed,
                }) as MeshLink,
                None => x as MeshLink,
            })
        })
    }
}

struct Node {
    s: Scratch,
    lane: MembershipLane,
    run: Running,
}

impl Node {
    fn m(&self) -> Arc<Membership> {
        self.lane.node().unwrap()
    }
    async fn ask(&self, req: Value) -> Value {
        let line = format!("{req}\n");
        serde_json::from_slice(&call_verified(&self.s.sock(), line.as_bytes()).await).unwrap()
    }
    fn names(&self) -> Vec<String> {
        self.run
            .core
            .view()
            .sorted_members()
            .into_iter()
            .map(|m| m.name)
            .collect()
    }
}

async fn node(net: &Arc<Net>, relays: &[&str]) -> Node {
    node_with(net, relays, 8).await
}

async fn node_with(net: &Arc<Net>, relays: &[&str], push_concurrency: usize) -> Node {
    let s = scratch(relays);
    let lane = MembershipLane::new(MembershipOptions {
        dialer: Some(Arc::new(PipeDialer(Arc::clone(net)))),
        push_timeout: Duration::from_secs(5),
        push_concurrency,
        ..MembershipOptions::default()
    });
    let run = start(&s, s.options(), &[&lane, &NoLinks]).await;
    let m = lane.node().unwrap();
    net.nodes
        .lock()
        .unwrap()
        .insert(run.core.keys().node_id.clone(), m);
    Node { s, lane, run }
}

/// `joiner` joins `inviter`'s mesh as `name` through the ops; the inviter's `invite --wait` answer and the token.
async fn join(inviter: &Node, joiner: &Node, name: &str) -> (Value, String) {
    let mut c = Client::verified(&inviter.s.sock()).await;
    c.send(b"{\"op\":\"invite\",\"ttlMs\":60000,\"wait\":true}\n")
        .await;
    let r = c.json().await;
    assert_eq!(r["relay"], RELAY, "{r}");
    let token = r["token"].as_str().unwrap().to_owned();
    assert!(r["command"].as_str().unwrap().ends_with(&token));
    let ls = joiner
        .ask(json!({"op": "join", "token": token, "name": name}))
        .await;
    assert!(ls["members"].as_array().is_some(), "{ls}");
    (c.json().await, token)
}

/// A permission change undone on drop (so the scratch folder can be removed).
struct Mode(PathBuf);
impl Mode {
    fn set(p: &std::path::Path, mode: u32) -> Mode {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        Mode(p.to_path_buf())
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

/// An admitted handle on `at` for `peer`'s sessions; its close reasons.
fn live_for(at: &Node, peer: &Node) -> Arc<Mutex<Vec<CloseWhy>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let noise = peer.run.core.keys().noise_pub.clone();
    at.run
        .core
        .admit(Live {
            keep: Box::new(move |v| v.member_by_noise(&noise).is_some()),
            close: Box::new(move |why| sink.lock().unwrap().push(why)),
        })
        .unwrap();
    seen
}

#[tokio::test]
async fn invite_join_push_revoke_and_the_sweep() {
    let net = Arc::new(Net::default());
    let (a, b, c) = (
        node(&net, &[RELAY]).await,
        node(&net, &[RELAY]).await,
        node(&net, &[RELAY]).await,
    );
    let (admitted, token) = join(&a, &b, "node-b").await;
    assert_eq!(admitted["t"], "admitted");
    assert_eq!(admitted["member"]["name"], "node-b");
    assert!(
        admitted.get("delivered").is_none(),
        "delivered joins say nothing more: {admitted}"
    );
    assert_eq!(b.names(), ["node-a", "node-b"]);
    // a used invite admits nobody else
    let d = node(&net, &[RELAY]).await;
    let e = d
        .ask(json!({"op": "join", "token": token, "name": "node-d"}))
        .await;
    assert_eq!(
        e["error"],
        "the invite is unknown, expired or already used (4401)"
    );
    assert_eq!(d.names(), ["node-a"], "its own mesh, unchanged");
    assert_eq!(b.run.core.view().mesh_id, a.run.core.view().mesh_id);
    // the burned invite is gone from offers.json, and the join's config change is on disk
    assert!(!a.m().book().any_live(a.run.core.now_ms()));
    assert_eq!(b.s.home.load_config().unwrap().name, "node-b");
    // a second join is served while B is a member: A pushes the joiner to B before the join returns
    join(&a, &c, "node-c").await;
    until(|| b.names() == ["node-a", "node-b", "node-c"]).await;
    // B renames itself and pushes; A and C take it
    let st = b.ask(json!({"op": "name", "name": "node-bee"})).await;
    assert_eq!(st["name"], "node-bee");
    assert!(
        st.get("impl").is_none(),
        "only the status op carries impl: {st}"
    );
    let pushed = b.ask(json!({"op": "push"})).await;
    let results: Vec<&str> = pushed["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["result"].as_str().unwrap())
        .collect();
    assert_eq!(results, ["taken", "taken"], "{pushed}");
    until(|| {
        a.names().contains(&"node-bee".to_owned()) && c.names().contains(&"node-bee".to_owned())
    })
    .await;
    // revoking B closes the handles A and C admitted for B, in the commit, before anything is announced
    let on_a = live_for(&a, &b);
    let on_c = live_for(&c, &b);
    let b_key = b.run.core.keys().sign_pub.clone();
    let r = a.ask(json!({"op": "revoke", "subject": b_key})).await;
    assert_eq!(r["results"][0]["name"], "node-c", "{r}");
    assert_eq!(r["results"][0]["result"], "taken");
    assert_eq!(
        r["results"].as_array().unwrap().len(),
        1,
        "a revoked member is not pushed to"
    );
    assert_eq!(*on_a.lock().unwrap(), [CloseWhy::NotMember]);
    assert!(c.run.core.view().revoked.contains_key(&b_key));
    assert_eq!(*on_c.lock().unwrap(), [CloseWhy::NotMember]);
    // the revoked node's pushes are refused by the gate of every member
    let r = b.ask(json!({"op": "push"})).await;
    for x in r["results"].as_array().unwrap() {
        assert_eq!(x["result"], "refused", "{r}");
    }
    // errors keep Go's texts
    let e = a.ask(json!({"op": "revoke", "subject": b_key})).await;
    assert_eq!(
        e["error"],
        "not a current member (a revoked one can only be revoked again with --compromised)"
    );
    let e = a
        .ask(json!({"op": "revoke", "subject": a.run.core.keys().sign_pub}))
        .await;
    assert_eq!(e["error"], "to remove this node, use goat2-pen leave");
    let e = a.ask(json!({"op": "name", "name": "Bad Name"})).await;
    assert_eq!(e["error"], "invalid name \"Bad Name\"");
    let e = c.ask(json!({"op": "join", "token": "nope"})).await;
    assert_eq!(e["error"], "not a goat2pen1_ invite token");
    let e = b.ask(json!({"op": "adopt"})).await;
    assert_eq!(e["error"], "no joined mesh to adopt");
}

#[tokio::test]
async fn owner_name_and_invite_answers() {
    let net = Arc::new(Net::default());
    let a = node(&net, &[RELAY]).await;
    let st = a.ask(json!({"op": "owner", "ownerName": "Jun"})).await;
    assert_eq!(st["owner"]["ownerName"], "Jun", "{st}");
    assert_eq!(
        st["owner"].as_object().unwrap().len(),
        2,
        "ownerName and updatedAt: {st}"
    );
    // the same name again signs nothing
    let n = a.run.core.records();
    a.ask(json!({"op": "owner", "ownerName": "Jun"})).await;
    assert_eq!(a.run.core.records(), n);
    let e = a.ask(json!({"op": "owner", "ownerName": " "})).await;
    assert_eq!(
        e["error"],
        "invalid owner name: 1 to 64 characters, not blank, no control characters"
    );
    let r = a.ask(json!({"op": "invite"})).await;
    let left = r["expiresAt"].as_i64().unwrap() - a.run.core.now_ms();
    assert!(
        (590_000..=600_000).contains(&left),
        "the default lifetime is 10 minutes: {left}"
    );
    let keys: Vec<&String> = r.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["command", "expiresAt", "relay", "token", "windowsCommand"]
    );
    let none = node(&net, &[]).await;
    assert_eq!(none.ask(json!({"op": "invite"})).await["error"], NO_RELAYS);
}

#[tokio::test]
async fn bound_invite_lines_are_refused_without_effect() {
    let net = Arc::new(Net::default());
    let a = node(&net, &[RELAY]).await;
    bound_lines_refused(&a).await;
}

#[tokio::test]
async fn a_waited_invite_that_expires_says_so_and_leaves_no_secret() {
    let net = Arc::new(Net::default());
    let a = node(&net, &[RELAY]).await;
    let mut c = Client::verified(&a.s.sock()).await;
    c.send(b"{\"op\":\"invite\",\"ttlMs\":200,\"wait\":true}\n")
        .await;
    assert!(c.json().await["token"].as_str().is_some());
    assert_eq!(c.json().await, json!({"t": "expired"}));
    assert!(!a.m().book().any_live(a.run.core.now_ms()));
    let saved = a.s.home.load_offers().unwrap();
    assert!(
        saved.by_id.is_empty(),
        "the expiry was written before it was answered"
    );
}

async fn bound_lines_refused(a: &Node) {
    for line in [
        &b"{\"op\":\"invite\",\"subject\":null}\n"[..],
        b"{\"op\":\"invite\",\"mintId\":null,\"ttlMs\":60000}\n",
        b"{\"op\":\"invite\",\"expiresAt\":null,\"wait\":true}\n",
        b"{\"op\":\"invite\",\"ttlMs\":60000,\"subject\":{\"signPub\":\"x\",\"noisePub\":\"y\",\"name\":\"z\"}}\n",
    ] {
        let out = call_verified(&a.s.sock(), line).await;
        assert_eq!(out, b"{\"error\":\"unknown op \\\"invite\\\"\"}\n", "{}", String::from_utf8_lossy(line));
    }
    assert!(!a.s.path("offers.json").exists(), "no invite was made");
    assert!(!a.m().book().any_live(a.run.core.now_ms()));
}

/// The raw initiator side of a sync, as a member that sends `records` after the responder's hello.
async fn push_raw(
    link: &dyn Link,
    have: Vec<String>,
    lines: Vec<Vec<goat2_pen_proto::mesh::record::Record>>,
) -> LinkError {
    let send = |m: Msg| async move {
        for p in encode_line(&m).unwrap() {
            link.send(&p).await.unwrap();
        }
    };
    send(Msg {
        t: "hello".into(),
        pen: "2.0".into(),
        have: Some(have),
        ..Msg::default()
    })
    .await;
    let mut r = LineReader::default();
    loop {
        r.push(&link.recv().await.unwrap());
        if let Some(m) = r.next_line().unwrap() {
            assert_eq!(m.t, "hello");
            break;
        }
    }
    for records in lines {
        send(Msg {
            t: "records".into(),
            records: Some(records.into_iter().map(Some).collect()),
            ..Msg::default()
        })
        .await;
    }
    send(Msg {
        t: "done".into(),
        ..Msg::default()
    })
    .await;
    loop {
        if let Err(e) = link.recv().await {
            return e;
        }
    }
}

#[tokio::test]
async fn d7a_a_sync_batch_that_locks_the_mesh_fails_the_node_closed() {
    let net = Arc::new(Net::default());
    let (a, b) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    join(&a, &b, "node-b").await;
    let session = live_for(&a, &b);
    let before = std::fs::read(a.s.path("mesh.json")).unwrap();
    // B signs a revoke of A and a lock-on over A's set
    let mut set = MeshFile::load(&a.s.home).unwrap().unwrap().set;
    let have = set.hashes();
    set.self_key = b.s.id.sign_pub_b64();
    let at = a.run.core.now_ms();
    let a_key = a.run.core.keys().sign_pub.clone();
    let revoke = RecordFields {
        subjects: Some(vec![a_key.clone()]),
        ..RecordFields::default()
    };
    let rev = set.append(&b.s.id, TYPE_REVOKE, at, &revoke).unwrap();
    let lock = set
        .append(
            &b.s.id,
            TYPE_LOCK,
            at,
            &RecordFields {
                on: true,
                ..RecordFields::default()
            },
        )
        .unwrap();
    assert!(set.view().explicit_lock);
    let (x, y) = pipe();
    let m = a.m();
    let peer = noise_of(&b.run.core);
    let served = tokio::spawn(async move {
        let y: MeshLink = y;
        m.serve_mesh(y.as_ref(), &peer, None).await
    });
    let x: MeshLink = x;
    let end = push_raw(x.as_ref(), have, vec![vec![rev, lock]]).await;
    assert_eq!(end.code(), close_code::NOT_KEPT, "{end}");
    assert_eq!(served.await.unwrap(), close_code::NOT_KEPT);
    let reason = a.run.core.fail_closed().expect("failed closed");
    assert!(reason.contains("locked"), "{reason}");
    assert!(matches!(
        session.lock().unwrap().as_slice(),
        [CloseWhy::FailClosed(_)]
    ));
    // nothing of the batch was committed or written: A is still a member and nothing is locked
    assert_eq!(std::fs::read(a.s.path("mesh.json")).unwrap(), before);
    assert!(a.run.core.view().members.contains_key(&a_key));
    assert!(!a.run.core.view().explicit_lock);
    let status: Value =
        serde_json::from_slice(&call(&a.s.sock(), b"{\"op\":\"status\"}\n").await).unwrap();
    assert!(status["failClosed"].as_str().is_some(), "{status}");
    let e = a.ask(json!({"op": "push"})).await;
    assert!(
        e["error"]
            .as_str()
            .unwrap()
            .starts_with("this node failed closed: "),
        "{e}"
    );
}

#[tokio::test]
async fn d7a_adopting_a_locked_set_fails_the_node_closed() {
    let net = Arc::new(Net::default());
    let a = node(&net, &[]).await;
    let before = std::fs::read(a.s.path("mesh.json")).unwrap();
    // a joined set that makes A a member and locks the mesh
    let mut j = MeshFile::load(&a.s.home).unwrap().unwrap();
    j.set.self_key = a.s.id.sign_pub_b64();
    j.set
        .append(
            &a.s.id,
            TYPE_LOCK,
            a.run.core.now_ms(),
            &RecordFields {
                on: true,
                ..RecordFields::default()
            },
        )
        .unwrap();
    j.save_file(&a.s.home, JOINED_FILE, None).unwrap();
    let e = a.ask(json!({"op": "adopt"})).await;
    assert!(e["error"].as_str().unwrap().contains("locked"), "{e}");
    assert!(a.run.core.fail_closed().is_some());
    assert_eq!(std::fs::read(a.s.path("mesh.json")).unwrap(), before);
}

#[tokio::test]
async fn a_merge_that_cannot_be_saved_is_kept_but_not_acknowledged() {
    let net = Arc::new(Net::default());
    let (a, b) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    join(&a, &b, "node-b").await;
    let mode = Mode::set(a.s.home.dir(), 0o500);
    b.ask(json!({"op": "name", "name": "node-bee"})).await;
    let r = b.ask(json!({"op": "push"})).await;
    assert_eq!(
        r["results"][0]["result"], "not taken: it cannot write its state folder (4507)",
        "{r}"
    );
    // kept in memory and published on A, shown in ls, not on disk
    until(|| a.names().contains(&"node-bee".to_owned())).await;
    let ls: Value = serde_json::from_slice(&call(&a.s.sock(), b"{\"op\":\"ls\"}\n").await).unwrap();
    assert!(
        ls["saveError"].as_str().is_some_and(|e| !e.is_empty()),
        "{ls}"
    );
    drop(mode);
    // the next sync's done retries the save first, and then it is taken
    let r = b.ask(json!({"op": "push"})).await;
    assert_eq!(r["results"][0]["result"], "taken", "{r}");
    assert!(a.run.core.save_error().is_empty());
    let on_disk = MeshFile::load(&a.s.home)
        .unwrap()
        .unwrap()
        .set
        .compute_view();
    assert!(on_disk.members.values().any(|m| m.name == "node-bee"));
}

#[tokio::test]
async fn a_join_that_cannot_be_saved_leaves_the_old_mesh() {
    let net = Arc::new(Net::default());
    let (a, c) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    let old = c.run.core.view();
    let token = a.ask(json!({"op": "invite", "ttlMs": 60000})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let mode = Mode::set(c.s.home.dir(), 0o500);
    let e = c
        .ask(json!({"op": "join", "token": token, "name": "node-c"}))
        .await;
    assert!(e["error"].as_str().is_some(), "{e}");
    assert_eq!(
        *c.run.core.view(),
        *old,
        "the old mesh, its view and its sessions stay"
    );
    drop(mode);
    assert_eq!(
        MeshFile::load(&c.s.home).unwrap().unwrap().set.mesh_id,
        old.mesh_id
    );
}

#[tokio::test]
async fn lock_off_signs_on_is_refused() {
    let net = Arc::new(Net::default());
    let a = node(&net, &[]).await;
    assert!(a.run.core.view().locked, "a mesh with no unlock is locked");
    let n = a.run.core.records();
    assert_eq!(
        a.ask(json!({"op": "lock", "on": true})).await["error"],
        LOCK_ON_REFUSED
    );
    assert_eq!(a.run.core.records(), n, "nothing signed");
    assert_eq!(
        a.ask(json!({"op": "lock"})).await,
        json!({"locked": false, "results": null})
    );
    assert_eq!(a.run.core.records(), n + 1);
    assert_eq!(
        a.ask(json!({"op": "lock"})).await,
        json!({"locked": false, "results": null})
    );
    assert_eq!(a.run.core.records(), n + 1, "off again signs nothing");
    assert!(a.run.core.fail_closed().is_none());
}

#[tokio::test]
async fn leave_revokes_itself_deletes_the_keys_and_stops() {
    let net = Arc::new(Net::default());
    let a = node(&net, &[]).await;
    assert_eq!(
        a.ask(json!({"op": "leave"})).await,
        json!({"results": null})
    );
    let reason = tokio::time::timeout(WAIT, a.run.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(reason, StopReason::Left);
    for f in ["identity.json", "mesh.json", "offers.json", "addrs.json"] {
        assert!(!a.s.path(f).exists(), "{f}");
    }
    assert!(a.s.path("left").exists());
}

/// Reads until the first whole line (the responder's hello).
async fn read_hello(link: &dyn Link) {
    let mut r = LineReader::default();
    loop {
        r.push(&link.recv().await.unwrap());
        if let Some(m) = r.next_line().unwrap() {
            assert_eq!(m.t, "hello");
            return;
        }
    }
}

#[tokio::test]
async fn a_record_ahead_of_its_signers_admit_waits_in_the_pool() {
    let net = Arc::new(Net::default());
    let (a, b) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    join(&a, &b, "node-b").await;
    // B admits a new machine X, and X renames itself; A gets X's record one line before X's admit
    let x = PenIdentity::generate().unwrap();
    let mut set = MeshFile::load(&a.s.home).unwrap().unwrap().set;
    let have = set.hashes();
    set.self_key = b.s.id.sign_pub_b64();
    let at = a.run.core.now_ms();
    let mut nonce = [0u8; 16];
    fill_random(&mut nonce).unwrap();
    let card = Card::make(
        &x,
        ChannelTag::Release,
        &set.mesh_id,
        &b.run.core.keys().node_id,
        &b64::encode(&nonce),
        "node-x",
    )
    .unwrap();
    let admit = RecordFields {
        card: Some(card),
        ..RecordFields::default()
    };
    // `append` counts from the set's own signer: start each signer's chain from its own records
    set.self_n = 0;
    set.self_last = String::new();
    let admit = set.append(&b.s.id, TYPE_ADMIT, at, &admit).unwrap();
    let rename = RecordFields {
        subject: x.sign_pub_b64(),
        name: "node-x2".into(),
        ..RecordFields::default()
    };
    set.self_n = 0;
    set.self_last = String::new();
    set.self_key = x.sign_pub_b64();
    let rename = set.append(&x, TYPE_NAME, at + 1, &rename).unwrap();
    assert_eq!(set.view().members[&x.sign_pub_b64()].name, "node-x2");
    let (l, y) = pipe();
    let m = a.m();
    let peer = noise_of(&b.run.core);
    let served = tokio::spawn(async move {
        let y: MeshLink = y;
        m.serve_mesh(y.as_ref(), &peer, None).await
    });
    let l: MeshLink = l;
    let end = push_raw(l.as_ref(), have, vec![vec![rename], vec![admit]]).await;
    assert_eq!(end.code(), close_code::NORMAL, "{end}");
    assert_eq!(served.await.unwrap(), close_code::NORMAL);
    // the pooled record was kept across the lines and promoted by the admit, in memory and on disk
    let x_key = x.sign_pub_b64();
    assert_eq!(a.run.core.view().members[&x_key].name, "node-x2");
    let disk = MeshFile::load(&a.s.home)
        .unwrap()
        .unwrap()
        .set
        .compute_view();
    assert_eq!(disk.members[&x_key].name, "node-x2");
}

#[tokio::test]
async fn a_session_ends_once_its_mesh_is_replaced() {
    let net = Arc::new(Net::default());
    let (a, b) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    let c = node(&net, &[RELAY]).await;
    join(&a, &b, "node-b").await;
    let (l, y) = pipe();
    let m = a.m();
    let peer = noise_of(&b.run.core);
    let served = tokio::spawn(async move {
        let y: MeshLink = y;
        m.serve_mesh(y.as_ref(), &peer, None).await
    });
    let l: MeshLink = l;
    read_hello(l.as_ref()).await;
    // while B's session waits for B's hello: A revokes B (alone again) and joins C's mesh
    let b_key = b.run.core.keys().sign_pub.clone();
    a.ask(json!({"op": "revoke", "subject": b_key})).await;
    let token = c.ask(json!({"op": "invite", "ttlMs": 60000})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let ls = a
        .ask(json!({"op": "join", "token": token, "name": "node-a2"}))
        .await;
    assert_eq!(ls["members"].as_array().unwrap().len(), 2, "{ls}");
    let hello = Msg {
        t: "hello".into(),
        pen: "2.0".into(),
        ..Msg::default()
    };
    for p in encode_line(&hello).unwrap() {
        l.send(&p).await.unwrap();
    }
    // the old session sends nothing of the new mesh and closes 4401
    let mut got = Vec::new();
    let end = loop {
        match l.recv().await {
            Ok(p) => got.push(p),
            Err(e) => break e,
        }
    };
    assert!(
        got.is_empty(),
        "{} bytes of the new mesh leaked",
        got.concat().len()
    );
    assert_eq!(end.code(), close_code::NOT_ADMITTED);
    assert_eq!(served.await.unwrap(), close_code::NOT_ADMITTED);
}

async fn token_of(c: &Node) -> String {
    c.ask(json!({"op": "invite", "ttlMs": 60000})).await["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn an_old_invite_never_survives_beside_a_new_mesh() {
    let net = Arc::new(Net::default());
    let (a, c) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    let (c2, c3) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    let old = a.ask(json!({"op": "invite", "ttlMs": 60000})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let old = InviteToken::parse(ChannelTag::Release, &old).unwrap();
    let old = invite_id(ChannelTag::Release, old.secret.as_slice());
    let joiner = noise_of(&c.run.core);
    assert!(a.m().join_psk(&old, &joiner).is_some());
    let mesh = a.run.core.view().mesh_id.clone();
    // 1. offers.json stays readable but cannot be removed: nothing is replaced, the old invite still works, and what
    //    a restart would load (mesh.json, offers.json) is still the old pair
    let mode = Mode::set(a.s.home.dir(), 0o500);
    let e = a
        .ask(json!({"op": "join", "token": token_of(&c).await, "name": "node-a2"}))
        .await;
    drop(mode);
    let e = e["error"].as_str().unwrap();
    assert!(
        e.contains("could not be removed") && e.contains("not adopted"),
        "{e}"
    );
    assert!(a.run.core.fail_closed().is_none());
    assert_eq!(a.run.core.view().mesh_id, mesh);
    assert!(a.m().join_psk(&old, &joiner).is_some());
    let disk = MeshFile::load(&a.s.home).unwrap().unwrap();
    assert_eq!(disk.set.mesh_id, mesh);
    assert!(
        a.s.home
            .load_offers()
            .unwrap()
            .by_id
            .iter()
            .any(|x| x.id == old)
    );
    // 2. the old invites are removed but the new mesh cannot be saved: the invites are written back, the old mesh stays
    std::fs::remove_file(a.s.path("mesh.json")).unwrap();
    std::fs::create_dir(a.s.path("mesh.json")).unwrap();
    std::fs::write(a.s.path("mesh.json").join("x"), b"x").unwrap();
    let e = a
        .ask(json!({"op": "join", "token": token_of(&c2).await, "name": "node-a2"}))
        .await;
    let e = e["error"].as_str().unwrap();
    assert!(
        !e.contains("join refused") && !e.contains("could not be removed"),
        "{e}"
    );
    assert_eq!(a.run.core.view().mesh_id, mesh);
    assert!(a.m().join_psk(&old, &joiner).is_some());
    assert!(
        a.s.home
            .load_offers()
            .unwrap()
            .by_id
            .iter()
            .any(|x| x.id == old)
    );
    // 3. a join that succeeds leaves no old invite on disk or in memory
    std::fs::remove_dir_all(a.s.path("mesh.json")).unwrap();
    let ls = a
        .ask(json!({"op": "join", "token": token_of(&c3).await, "name": "node-a2"}))
        .await;
    assert_eq!(ls["members"].as_array().unwrap().len(), 2, "{ls}");
    assert!(a.m().join_psk(&old, &joiner).is_none());
    assert!(!a.s.path("offers.json").exists());
    assert_ne!(
        MeshFile::load(&a.s.home).unwrap().unwrap().set.mesh_id,
        mesh
    );
}

#[tokio::test]
async fn a_push_dialed_before_a_replacement_sends_nothing_of_the_new_mesh() {
    let net = Arc::new(Net::default());
    let (a, b, c) = (
        node(&net, &[RELAY]).await,
        node(&net, &[RELAY]).await,
        node(&net, &[RELAY]).await,
    );
    join(&a, &b, "node-b").await;
    let (reached, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    *net.hold.lock().unwrap() = Some((
        a.run.core.keys().node_id.clone(),
        Arc::clone(&reached),
        Arc::clone(&release),
    ));
    let m = a.m();
    let push = tokio::spawn(async move { m.push_all().await });
    tokio::time::timeout(WAIT, reached.notified())
        .await
        .unwrap();
    // while the dial to B is open: A revokes B, then joins C's mesh
    let b_key = b.run.core.keys().sign_pub.clone();
    a.ask(json!({"op": "revoke", "subject": b_key})).await;
    let token = c.ask(json!({"op": "invite", "ttlMs": 60000})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let ls = a
        .ask(json!({"op": "join", "token": token, "name": "node-a"}))
        .await;
    assert_eq!(ls["members"].as_array().unwrap().len(), 2, "{ls}");
    let before = b.run.core.records();
    release.notify_one();
    let res = tokio::time::timeout(WAIT, push)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(res[0].result, format!("error: {STALE_PUSH}"), "{res:?}");
    assert_eq!(b.run.core.records(), before);
    assert_eq!(b.names(), ["node-a", "node-b"]);
}

#[tokio::test]
async fn a_join_that_fails_closed_midway_burns_no_invite() {
    let net = Arc::new(Net::default());
    let (a, c) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    let token = a.ask(json!({"op": "invite", "ttlMs": 60000})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    *net.fail_on_join.lock().unwrap() = Some(c.run.core.keys().node_id.clone());
    let e = c
        .ask(json!({"op": "join", "token": token, "name": "node-c"}))
        .await;
    assert!(
        e["error"]
            .as_str()
            .unwrap()
            .starts_with("this node failed closed: "),
        "{e}"
    );
    // the inviter got no card: its invite is still live and it admitted nobody
    until(|| a.m().book().any_live(a.run.core.now_ms())).await;
    assert_eq!(a.names(), ["node-a"]);
}

#[tokio::test]
async fn a_leave_that_fails_closed_midway_keeps_the_keys() {
    let net = Arc::new(Net::default());
    let a = node_with(&net, &[RELAY], 1).await;
    let (b, c) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    join(&a, &b, "node-b").await;
    join(&a, &c, "node-c").await;
    // the first dial of A's leave fails A closed, as a refused batch arriving meanwhile would
    *net.fail_on_dial.lock().unwrap() = Some(a.run.core.keys().node_id.clone());
    let e = a.ask(json!({"op": "leave"})).await;
    assert!(
        e["error"]
            .as_str()
            .unwrap()
            .starts_with("this node failed closed: "),
        "{e}"
    );
    assert!(a.s.path("identity.json").exists());
    assert!(!a.s.path("left").exists());
    // a failed-closed node dials nobody
    let dials = net.dials.load(Ordering::SeqCst);
    for r in a.m().push_all().await.unwrap() {
        assert!(
            r.result.starts_with("error: this node failed closed: "),
            "{r:?}"
        );
    }
    assert_eq!(net.dials.load(Ordering::SeqCst), dials);
}

#[tokio::test]
async fn a_members_own_leave_is_taken_before_its_session_closes() {
    let net = Arc::new(Net::default());
    let (a, b) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    join(&a, &b, "node-b").await;
    let b_key = b.run.core.keys().sign_pub.clone();
    let sweeps = net.sweeps.load(Ordering::SeqCst);
    let r = b.ask(json!({"op": "leave"})).await;
    assert_eq!(r["results"][0]["result"], "taken", "{r}");
    assert!(a.run.core.view().revoked.contains_key(&b_key));
    // the session that carried B's own revoke stayed open until A's done: the gate did not close it
    assert_eq!(net.sweeps.load(Ordering::SeqCst), sweeps);
}

#[tokio::test]
async fn failing_closed_cuts_a_join_send_under_way() {
    let net = Arc::new(Net::default());
    let (a, c) = (node(&net, &[RELAY]).await, node(&net, &[RELAY]).await);
    let token = token_of(&a).await;
    let (reached, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let closed = Arc::new(AtomicBool::new(false));
    *net.hold_join_send.lock().unwrap() = Some(HoldSend {
        node: c.run.core.keys().node_id.clone(),
        reached: Arc::clone(&reached),
        release: Arc::clone(&release),
        closed: Arc::clone(&closed),
    });
    let sock = c.s.sock();
    let joined = tokio::spawn(async move {
        let line = format!(
            "{}\n",
            json!({"op": "join", "token": token, "name": "node-c"})
        );
        call_verified(&sock, line.as_bytes()).await
    });
    // C's card send is under way when C fails closed: the gate closes the link before the card goes
    tokio::time::timeout(WAIT, reached.notified())
        .await
        .unwrap();
    c.run
        .core
        .enter_fail_closed("a refused batch arrived (test)");
    until(|| closed.load(Ordering::SeqCst)).await;
    release.notify_one();
    let out: Value =
        serde_json::from_slice(&tokio::time::timeout(WAIT, joined).await.unwrap().unwrap())
            .unwrap();
    assert!(out["error"].as_str().is_some(), "{out}");
    until(|| a.m().book().any_live(a.run.core.now_ms())).await;
    assert_eq!(
        a.names(),
        ["node-a"],
        "the inviter got no card and admitted nobody"
    );
}

#[tokio::test]
async fn a_second_daemon_on_a_running_home_writes_no_invites() {
    let net = Arc::new(Net::default());
    let a = node(&net, &[RELAY]).await;
    // an invite that expires at once: a prune would drop it from offers.json
    a.ask(json!({"op": "invite", "ttlMs": 1})).await;
    let before = std::fs::read(a.s.path("offers.json")).unwrap();
    until(|| !a.m().book().any_live(a.run.core.now_ms())).await;
    let lane = MembershipLane::new(MembershipOptions::default());
    let mut second = goat2_pen_node::Daemon::new(a.s.options()).unwrap();
    second.install(&lane).unwrap();
    let e = second
        .run(std::future::pending())
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("already running"), "{e}");
    assert_eq!(std::fs::read(a.s.path("offers.json")).unwrap(), before);
}

/// A home whose mesh has 15 lock-on records and a later lock-off in force whose hash sorts last among the 16, and the
/// smallest lock-on: resent, it takes a share place again and pushes the unlock out (a drop-only merge that relocks).
fn locked_by_replay() -> (Scratch, Record) {
    for attempt in 0..2000i64 {
        let s = scratch(&[]);
        let mut m = MeshFile::load(&s.home).unwrap().unwrap();
        m.set.self_key = s.id.sign_pub_b64();
        let mut locks = Vec::new();
        for k in 0..15 {
            let on = RecordFields {
                on: true,
                ..RecordFields::default()
            };
            locks.push(
                m.set
                    .append(&s.id, TYPE_LOCK, 1_700_000_002_000 + k, &on)
                    .unwrap(),
            );
        }
        let off = m
            .set
            .append(
                &s.id,
                TYPE_LOCK,
                1_700_000_010_000 + attempt,
                &RecordFields::default(),
            )
            .unwrap();
        if locks.iter().all(|l| l.sum < off.sum) {
            assert!(!m.set.compute_view().locked);
            m.save(&s.home).unwrap();
            let smallest = locks.iter().min_by_key(|l| l.sum).unwrap().clone();
            return (s, Record::new(smallest.body, smallest.sig));
        }
    }
    panic!("no unlock sorted last in 2000 attempts");
}

#[tokio::test]
async fn d7a_a_shared_replay_that_only_drops_records_fails_the_node_closed() {
    let (s, resent) = locked_by_replay();
    let lane = MembershipLane::new(MembershipOptions::default());
    let run = start(&s, s.options(), &[&lane]).await;
    assert!(!run.core.view().locked);
    let before = std::fs::read(s.path("mesh.json")).unwrap();
    let have = MeshFile::load(&s.home).unwrap().unwrap().set.hashes();
    let (x, y) = pipe();
    let m = lane.node().unwrap();
    let peer = noise_of(&run.core);
    let served = tokio::spawn(async move {
        let y: MeshLink = y;
        m.serve_mesh(y.as_ref(), &peer, None).await
    });
    let x: MeshLink = x;
    let end = push_raw(x.as_ref(), have, vec![vec![resent]]).await;
    assert_eq!(end.code(), close_code::NOT_KEPT, "{end}");
    assert_eq!(served.await.unwrap(), close_code::NOT_KEPT);
    assert!(run.core.fail_closed().unwrap().contains("locked"));
    assert!(
        !run.core.view().locked,
        "the relocked set was not installed"
    );
    assert_eq!(std::fs::read(s.path("mesh.json")).unwrap(), before);
}
