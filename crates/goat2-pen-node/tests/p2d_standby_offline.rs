//! Offline members on every dial path of a node: the shared offline memory (service dials, `tcp` streams, mesh pushes and
//! room key exchanges, whatever relays each one races), and the standby backoff that the node, its restart and the CLI's
//! dials share through one file and that a member's return ends.
#![cfg(unix)]

#[path = "standby_support.rs"]
mod front;
#[path = "p2d_support.rs"]
mod support;

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use front::Front;
use futures_util::future::BoxFuture;
use goat2_pen_net::clock::{Cancel, Clock as _, ManualClock};
use goat2_pen_net::conn::{BoxConn, LinkError, close_code};
use goat2_pen_net::pathrace::runtime::PathDialer;
use goat2_pen_net::socket::NetEnv;
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::services::{OpenRequest, Target as Stream};
use goat2_pen_node::sessions::{Paths, SessionsLane, Target};
use goat2_pen_node::standby::{STANDBY_OFFLINE_FILE, StandbyPolicy, set_relay_role};
use goat2_pen_node::wiring::cli_opener;
use goat2_pen_node::{Core, Install, Lane};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::{PqMode, SessionPayload};
use goat2_pen_proto::relay_roles::RelayRole;
use goat2_pen_store::mesh_file::MeshFile;
use support::*;

const P: &str = "https://primary.example";
const F: &str = "https://fallback.example";
const S: &str = "https://standby.example";
const SEC: Duration = Duration::from_secs(1);

/// Every relay answers 4404; the dials are counted.
#[derive(Default)]
struct Offline(Mutex<HashMap<String, usize>>);

impl Offline {
    fn dials(&self, url: &str) -> usize {
        self.0.lock().unwrap().get(url).copied().unwrap_or(0)
    }
}

impl PathDialer for Offline {
    fn dial_relay(&self, u: String, _: String) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        *self.0.lock().unwrap().entry(u).or_default() += 1;
        Box::pin(async { Err(LinkError::closed(close_code::OFFLINE)) })
    }
    fn dial_direct(&self, u: String, n: String) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial_relay(u, n)
    }
}

/// A link driver that connects nothing: the node is one that uses relays, and its test dials.
struct NoLinks;

impl LinkDriver for NoLinks {
    fn start(&self, _: &Arc<Core>, _: &RelayPlan) {}
    fn stop(&self, _: &Arc<Core>, _: &str) {}
}

impl Lane for NoLinks {
    fn name(&self) -> &'static str {
        "no-links"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.links(Arc::new(NoLinks))
    }
}

/// A node that shares a mesh with `peer`, S standing by, on `clock` with `dialer`; the home survives a restart.
async fn node(s: Scratch, clock: &Arc<ManualClock>, dialer: &Arc<Offline>) -> Node {
    let lane = SessionsLane::with_env(NetEnv {
        clock: clock.clone(),
        ..NetEnv::system()
    });
    lane.sessions().set_dialer(Arc::clone(dialer) as _);
    let (mut o, log) = options(&s, PqMode::Prefer);
    let c = Arc::clone(clock);
    o.now = Arc::new(move || c.wall());
    start(s, o, log, &lane, &[&NoLinks]).await
}

fn stream(kind: &str) -> SessionPayload {
    let mut p = SessionPayload::service("echo", false);
    if kind != "service" {
        p.stream = kind.into();
        p.name = None;
    }
    p
}

/// One dial over each path of the node, each racing the relays its lane would.
async fn dial_every_path(n: &Node, peer: &Target) {
    let paths = |relays: &[&str], fallback: &[&str]| Paths {
        relays: relays.iter().map(|u| (*u).to_owned()).collect(),
        fallback: fallback.iter().map(|u| (*u).to_owned()).collect(),
        ..Paths::default()
    };
    let (sx, core, owner) = (&n.sessions, &n.core, Cancel::new());
    let mut codes = Vec::new();
    for (payload, paths) in [
        (stream("service"), paths(&[P, S], &[F])),
        (stream("service"), paths(&[P], &[])),
        (SessionPayload::tcp(22), paths(&[P, S], &[])),
        (stream("account-room-key"), paths(&[P, S], &[F])),
    ] {
        codes.push(
            sx.open_member(core, peer, payload, &paths, &owner)
                .await
                .map(|_| ()),
        );
    }
    let push = paths(&[S, P], &[F]);
    codes.push(
        sx.open_member_push(core, peer, stream("mesh"), &push, &owner)
            .await
            .map(|_| ()),
    );
    for c in codes {
        assert!(c.unwrap_err().to_string().contains("4404"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_dial_path_shares_what_the_others_learned_about_an_offline_member() {
    let s = scratch("node-a", &[P.into(), S.into()]);
    s.found("node-a");
    let id = PenIdentity::generate().unwrap();
    {
        let mut m = MeshFile::load(&s.home).unwrap().unwrap();
        let mesh = m.set.mesh_id.clone();
        admit_card(&mut m, &s.id, card(&id, &mesh, &s.id.node_id(), "node-b")).unwrap();
        m.save(&s.home).unwrap();
    }
    set_relay_role(&s.home, S, RelayRole::Standby).unwrap();
    let peer = Target {
        node_id: id.node_id(),
        noise_pub: *id.noise_pub(),
    };
    let (clock, dialer) = (ManualClock::new(), Arc::new(Offline::default()));
    let n = node(s, &clock, &dialer).await;

    // five dials over four different relay lists: two 4404s teach the primary's wait, one the standby's
    dial_every_path(&n, &peer).await;
    assert_eq!(
        (dialer.dials(P), dialer.dials(F), dialer.dials(S)),
        (2, 2, 1)
    );
    dial_every_path(&n, &peer).await;
    assert_eq!((dialer.dials(P), dialer.dials(F)), (2, 2));
    // the primaries' wait grows (5 s, 10 s, 20 s) while the standby's one minute holds
    for (wait, dials) in [(5, 3), (9, 3), (1, 4), (19, 4), (1, 5)] {
        clock.advance(wait * SEC);
        dial_every_path(&n, &peer).await;
        assert_eq!(dialer.dials(P), dials, "after another {wait} s");
    }
    assert_eq!(dialer.dials(S), 1);
    let meta = std::fs::metadata(n.s.home.path(STANDBY_OFFLINE_FILE)).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);

    // a restart keeps the wait: the primary is asked again, the standby is not
    let n = node(n.stop().await, &clock, &dialer).await;
    dial_every_path(&n, &peer).await;
    assert_eq!(dialer.dials(P), 7);
    assert_eq!(dialer.dials(S), 1);
    // 35 s passed; at 60 s the standby is asked once more, and the next wait is two minutes
    clock.advance(25 * SEC);
    dial_every_path(&n, &peer).await;
    assert_eq!(dialer.dials(S), 2);
    let left = n.core.standby().backoff().wait_left(&id.noise_pub_b64());
    assert_eq!(left, 120 * SEC);
    n.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_one_shot_commands_reach_an_offline_members_standby_once() {
    // the member has no uplink on either relay, so both answer 4404
    let relays = [PenRelay::spawn(), PenRelay::spawn()];
    let p = Front::start(&relays[0].url).await;
    let st = Front::start(&relays[1].url).await;
    let s = scratch("node-a", &[p.url.clone(), st.url.clone()]);
    set_relay_role(&s.home, &st.url, RelayRole::Standby).unwrap();
    let peer = PenIdentity::generate().unwrap();
    for _ in 0..4 {
        // each command is a process of its own: nothing but the home is shared
        let policy = StandbyPolicy::open(&s.home, Arc::new(SystemTime::now), &|m| panic!("{m}"));
        let me = PenIdentity::from_seeds(*s.id.sign_seed(), *s.id.noise_priv()).unwrap();
        let opener = cli_opener(s.home.channel(), Arc::new(me), PqMode::Prefer, policy);
        let request = OpenRequest {
            node_id: peer.node_id(),
            noise_pub: peer.noise_pub_b64(),
            target: Stream::Tcp(22),
            direct: Vec::new(),
            relays: vec![p.url.clone(), st.url.clone()],
            fallback: Vec::new(),
        };
        let failed = tokio::time::timeout(WAIT, opener.open(request))
            .await
            .unwrap();
        assert_eq!(failed.unwrap_err().code, close_code::OFFLINE);
    }
    assert_eq!((p.dials(), st.dials()), (4, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_that_comes_in_ends_its_standby_wait() {
    let relay = PenRelay::spawn();
    let a = scratch("node-a", std::slice::from_ref(&relay.url));
    a.found("node-a");
    let b = scratch("node-b", &[]);
    {
        let mut m = MeshFile::load(&a.home).unwrap().unwrap();
        let mesh = m.set.mesh_id.clone();
        admit_card(&mut m, &a.id, card(&b.id, &mesh, &a.id.node_id(), "node-b")).unwrap();
        m.save(&a.home).unwrap();
    }
    b.copy_mesh_from(&a);
    let key = b.id.noise_pub_b64();
    let soon = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3000;
    let saved = serde_json::json!({"peers": [
        {"peer": key, "epoch": 1, "waitSecs": 3600, "nextAllowedUnixSecs": soon},
        {"peer": "another", "epoch": 2, "waitSecs": 3600, "nextAllowedUnixSecs": soon},
    ]});
    std::fs::write(a.home.path(STANDBY_OFFLINE_FILE), saved.to_string()).unwrap();

    let lane = SessionsLane::new();
    let links = TestLinks::new(&a.id, &lane.sessions());
    let (o, log) = options(&a, PqMode::Prefer);
    let a = start(a, o, log, &lane, &[&LinksLane(Arc::clone(&links))]).await;
    let (o, log) = options(&b, PqMode::Prefer);
    let b = start(b, o, log, &SessionsLane::new(), &[]).await;
    until("A's uplink authenticated", || {
        links.authed.load(std::sync::atomic::Ordering::SeqCst) > 0
    })
    .await;
    assert!(a.core.standby().backoff().wait_left(&key) > 2900 * SEC);
    let k = a.core.keys();
    let target = Target {
        node_id: k.node_id.clone(),
        noise_pub: goat2_pen_proto::identity::decode_key_32(&k.noise_pub).unwrap(),
    };
    let paths = Paths {
        relays: vec![relay.url.clone()],
        ..Paths::default()
    };
    let opened = b
        .sessions
        .open_member(
            &b.core,
            &target,
            SessionPayload::tcp(1),
            &paths,
            &Cancel::new(),
        )
        .await
        .unwrap();
    let waits = a.core.standby().backoff();
    until("A forgot B's wait", || waits.wait_left(&key).is_zero()).await;
    assert!(waits.wait_left("another") > 2900 * SEC, "only B's");
    drop(opened);
    b.stop().await;
    a.stop().await;
}
