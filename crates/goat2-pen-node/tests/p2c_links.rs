//! P2-C live tests: `Daemon::install(&LinksLane)` against Go `relay serve --plain` built from this checkout. The
//! uplink comes up and is listed; the zero-relay gate holds and releases it; a second uplink with the node's identity
//! makes the relay end the node's uplink 4409 and the node takes it back; op `relays` adds, removes and refuses relays;
//! a wake jump on an injected clock redials every uplink, a normal tick and a 10 s step do not; renewal moves the
//! uplink to a new socket without leaving `up`, or in band on a relay that checks entitlements; stop and the D7a
//! fail-closed state end every uplink task.
#![cfg(unix)]

#[path = "p2c_support.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_pen_net::clock::{ManualClock, SharedClock};
use goat2_pen_net::socket::NetEnv;
use goat2_pen_net::uplink::{Uplink, UplinkError, UplinkOptions};
use goat2_pen_node::runtime::ports::ReachPolicy;
use goat2_pen_node::runtime::{Core, Install, Lane};
use goat2_pen_store::account_state::SIGNOUT_PENDING_FILE;
use support::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_uplink_comes_up_is_listed_and_ends_with_the_daemon() {
    let relay = PenRelay::spawn(&[]);
    let s = scratch(&[relay.url()]);
    let logs = Logs::default();
    let l = lane(link_options(None));
    let links = Arc::clone(l.links());
    let d = start(options(&s, false, &logs), &[&l]).await;
    until("uplink up", || d.core.relays().uplink_state() == "up").await;
    assert_eq!(
        relays(&d.core),
        vec![(relay.url(), "up".into(), String::new())]
    );
    let snap = String::from_utf8(d.core.current_snapshot_line().to_vec()).unwrap();
    assert!(
        snap.contains(&format!(
            "{{\"url\":\"{}\",\"uplink\":\"up\"}}",
            relay.url()
        )),
        "{snap}"
    );
    assert_eq!(links.authentications(&relay.url()), 1);
    assert!(links.relay_reached_up());
    // the up announcement and daemon.json follow the board
    count(&mut links.ups(), 1).await;
    until("daemon.json up", || {
        std::fs::read_to_string(s.home.path("daemon.json"))
            .is_ok_and(|j| j.contains("\"uplink\": \"up\""))
    })
    .await;
    // a round trip is recorded once the relay answers a ping
    until("rtt", || d.core.relays().states(&[])[0].rtt_ms > 0).await;
    let core = Arc::clone(&d.core);
    d.stop().await;
    assert_eq!(
        links.running_tasks(),
        0,
        "every uplink task ended with the daemon"
    );
    assert!(
        !s.home.path("daemon.json").exists(),
        "daemon.json is not written again after the stop"
    );
    assert_eq!(core.relays().uplink_state(), "stopped");
}

struct Reach(Arc<AtomicBool>);

impl ReachPolicy for Reach {
    fn meant_to_be_reached(&self, _core: &Core) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl Lane for Reach {
    fn name(&self) -> &'static str {
        "reach-test"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.reach(Arc::new(Reach(Arc::clone(&self.0))));
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_signed_out_node_nobody_reaches_stays_anonymous_until_a_reach_policy_opens_the_gate() {
    let relay = PenRelay::spawn(&[]);
    let s = scratch(&[relay.url()]);
    let logs = Logs::default();
    let l = lane(link_options(None));
    let links = Arc::clone(l.links());
    let flag = Arc::new(AtomicBool::new(false));
    let reach = Reach(Arc::clone(&flag));
    let d = start(options(&s, true, &logs), &[&l, &reach]).await;
    assert_eq!(
        relays(&d.core),
        vec![(relay.url(), "anonymous".into(), String::new())]
    );
    assert_eq!(
        links.running_tasks(),
        0,
        "no uplink while the gate is closed"
    );
    flag.store(true, Ordering::SeqCst);
    d.core.poke_reach();
    until("uplink up", || d.core.relays().uplink_state() == "up").await;
    flag.store(false, Ordering::SeqCst);
    d.core.poke_reach();
    until("anonymous again", || {
        d.core.relays().uplink_state() == "anonymous"
    })
    .await;
    until("uplink ended", || links.running_tasks() == 0).await;
    assert_eq!(
        relays(&d.core),
        vec![(relay.url(), "anonymous".into(), String::new())]
    );
    d.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_uplink_with_this_identity_replaces_the_node_4409_and_the_node_takes_it_back() {
    let relay = PenRelay::spawn(&[]);
    let s = scratch(&[relay.url()]);
    let logs = Logs::default();
    let mut o = link_options(None);
    o.replaced_backoff = Duration::from_secs(2);
    o.replaced_max_backoff = Duration::from_secs(2);
    let l = lane(o);
    let d = start(options(&s, false, &logs), &[&l]).await;
    // the relay has authenticated the node's uplink once it answered its first ping
    until("rtt", || {
        d.core
            .relays()
            .states(&[])
            .first()
            .is_some_and(|r| r.rtt_ms > 0)
    })
    .await;
    let stray = Uplink::new(
        &relay.url(),
        Arc::new(s.identity()),
        NetEnv::system(),
        UplinkOptions::default(),
    );
    let cancel = goat2_pen_net::clock::Cancel::new();
    let (u, c) = (Arc::clone(&stray), cancel.clone());
    let ran = tokio::spawn(async move { u.run(&c).await });
    until("replaced", || d.core.relays().uplink_state() == "replaced").await;
    assert!(logs.has("uplink replaced by another pen for this node (4409); dialing again in"));
    // the node dials again after its 4409 step and the relay replaces the stray uplink in turn
    let ended = tokio::time::timeout(WAIT, ran).await.unwrap().unwrap();
    assert_eq!(ended, UplinkError::Replaced);
    until("up again", || d.core.relays().uplink_state() == "up").await;
    cancel.cancel();
    d.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn op_relays_adds_removes_and_refuses_relays_and_the_uplinks_follow() {
    let (a, b) = (PenRelay::spawn(&[]), PenRelay::spawn(&[]));
    let s = scratch(&[a.url()]);
    let logs = Logs::default();
    let l = lane(link_options(None));
    let d = start(options(&s, false, &logs), &[&l]).await;
    until("a up", || d.core.relays().uplink_state() == "up").await;
    let both = format!(
        "{{\"op\":\"relays\",\"relays\":[\"{}\",\"{}/\"]}}",
        a.url(),
        b.url()
    );
    let v = call(&s.sock(), &both).await;
    assert!(v.get("impl").is_none() && v["nodeId"].is_string(), "{v}");
    let urls: Vec<&str> = v["relays"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["url"].as_str().unwrap())
        .collect();
    assert_eq!(urls, [a.url(), b.url()]);
    until("b up", || state_of(&d.core, &b.url()) == "up").await;
    assert_eq!(
        s.home.load_config().unwrap().relay_list(),
        vec![a.url(), b.url()]
    );
    // a bad list is refused with Go's text and changes nothing
    let v = call(
        &s.sock(),
        "{\"op\":\"relays\",\"relays\":[\"http://relay.example\"]}",
    )
    .await;
    assert_eq!(
        v["error"],
        "relay \"http://relay.example\": plain http only for loopback hosts"
    );
    assert_eq!(
        s.home.load_config().unwrap().relay_list(),
        vec![a.url(), b.url()]
    );
    // remove a
    let v = call(
        &s.sock(),
        &format!("{{\"op\":\"relays\",\"relays\":[\"{}\"]}}", b.url()),
    )
    .await;
    assert_eq!(v["relays"].as_array().unwrap().len(), 1, "{v}");
    until("b up alone", || {
        relays(&d.core) == vec![(b.url(), "up".into(), String::new())]
    })
    .await;
    // none: direct / Tailscale mode, recorded as relaysOff
    let v = call(&s.sock(), "{\"op\":\"relays\",\"relays\":[]}").await;
    assert_eq!(v["uplink"], "stopped", "{v}");
    let c = s.home.load_config().unwrap();
    assert!(c.relay_list().is_empty() && c.relays_off);
    d.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wall_clock_jump_over_ten_seconds_redials_every_uplink_once() {
    let (r1, r2) = (PenRelay::spawn(&[]), PenRelay::spawn(&[]));
    let s = scratch(&[r1.url(), r2.url()]);
    let logs = Logs::default();
    let clock = ManualClock::new();
    let l = lane(link_options(Some(Arc::clone(&clock) as SharedClock)));
    let links = Arc::clone(l.links());
    let d = start(options(&s, false, &logs), &[&l]).await;
    let auths = || {
        (
            links.authentications(&r1.url()),
            links.authentications(&r2.url()),
        )
    };
    until("both up", || {
        auths() == (1, 1) && d.core.relays().states(&[]).iter().all(|r| r.uplink == "up")
    })
    .await;
    let mut ticks = links.wake_ticks();
    let tick = |wall: u64| {
        let clock = Arc::clone(&clock);
        async move {
            sleepers(&clock, 1).await;
            clock.advance_wall(Duration::from_secs(wall));
            clock.advance(Duration::from_secs(5));
        }
    };
    // a normal tick, then a wall clock exactly 10 s ahead: no wake
    tick(0).await;
    count(&mut ticks, 1).await;
    tick(10).await;
    count(&mut ticks, 2).await;
    assert_eq!(*links.wakes().borrow(), 0);
    assert_eq!(auths(), (1, 1));
    // a minute asleep: one wake, every uplink dials again
    tick(60).await;
    count(&mut ticks, 3).await;
    assert_eq!(*links.wakes().borrow(), 1);
    assert!(logs.has("woke after about 1m0s asleep; redialing the relays"));
    until("both redialed", || auths() == (2, 2)).await;
    until("up again", || {
        d.core.relays().states(&[]).iter().all(|r| r.uplink == "up")
    })
    .await;
    // the next normal tick is no wake and no redial
    tick(0).await;
    count(&mut ticks, 4).await;
    assert_eq!(*links.wakes().borrow(), 1);
    assert_eq!(auths(), (2, 2));
    d.stop().await;
}

/// Renews to `t2` and proves through `watch.snapshot` that every frame published meanwhile listed the relay `up`: a
/// later frame with distinct LAN advice is the barrier after which no frame of the renewal can still arrive.
async fn renew_and_watch(
    d: &Running,
    s: &Scratch,
    links: &goat2_pen_node::links::Links,
    relay: &str,
    check: impl Fn() -> bool,
) {
    let (frames, reader) = watch_relays(&s.sock()).await;
    until("first frame", || !frames.lock().unwrap().is_empty()).await;
    links.renew_uplinks();
    until("renewed", check).await;
    d.core.set_lan_advice("barrier");
    until("barrier frame", || {
        frames.lock().unwrap().iter().any(|f| f.0 == "barrier")
    })
    .await;
    let seen = frames.lock().unwrap().clone();
    for (advice, rs) in &seen {
        assert!(
            rs.iter().any(|(u, up)| u == relay && up == "up")
                && rs.iter().all(|(_, up)| up == "up"),
            "a frame left up during the renewal: {advice:?} {rs:?}"
        );
    }
    reader.abort();
    assert!(
        reader.await.is_err_and(|e| e.is_cancelled()),
        "the reader parsed every frame until aborted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_renewal_the_relay_refuses_in_band_moves_the_uplink_to_a_new_socket_without_leaving_up() {
    let signer = Signer::new();
    let key = signer.key_flag();
    let relay = PenRelay::spawn(&["--require-entitlement", "--entitlement-key", &key]);
    let s = scratch(&[relay.url()]);
    let node = s.identity().node_id();
    let logs = Logs::default();
    let token = Arc::new(TestToken::default());
    let (t1, t2) = (signer.token(&node, 1200), signer.token(&node, 600));
    *token.0.lock().unwrap() = t1.clone();
    let mut o = link_options(None);
    o.entitlement = Some(Arc::clone(&token) as _);
    let l = lane(o);
    let links = Arc::clone(l.links());
    let d = start(options(&s, false, &logs), &[&l]).await;
    until("uplink up", || d.core.relays().uplink_state() == "up").await;
    assert!(links.uplinks_renewed_to(&t1));
    until("rtt", || d.core.relays().states(&[])[0].rtt_ms > 0).await;
    // an earlier expiry: the relay refuses it in band ("entitlement not later") but takes it on a new upgrade
    *token.0.lock().unwrap() = t2.clone();
    renew_and_watch(&d, &s, &links, &relay.url(), || {
        links.uplinks_renewed_to(&t2) && logs.has("uplink renewed with the refreshed entitlement")
    })
    .await;
    assert!(logs.has(
        "in-band entitlement renewal failed (relay refused the renewed entitlement: entitlement not later); renewing the uplink socket"
    ));
    assert_eq!(links.authentications(&relay.url()), 2, "one fresh socket");
    // a renewal with nothing new to present changes nothing
    links.renew_uplinks();
    until("renewal settled", || links.running_tasks() == 1).await;
    assert_eq!(links.authentications(&relay.url()), 2);
    d.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_that_checks_entitlements_takes_the_renewal_in_band_on_the_live_socket() {
    let signer = Signer::new();
    let key = signer.key_flag();
    let relay = PenRelay::spawn(&["--require-entitlement", "--entitlement-key", &key]);
    let s = scratch(&[relay.url()]);
    let node = s.identity().node_id();
    let logs = Logs::default();
    let token = Arc::new(TestToken::default());
    *token.0.lock().unwrap() = signer.token(&node, 600);
    let mut o = link_options(None);
    o.entitlement = Some(Arc::clone(&token) as _);
    let l = lane(o);
    let links = Arc::clone(l.links());
    let d = start(options(&s, false, &logs), &[&l]).await;
    until("uplink up", || d.core.relays().uplink_state() == "up").await;
    // the capability comes before the first pong
    until("rtt", || d.core.relays().states(&[])[0].rtt_ms > 0).await;
    let later = signer.token(&node, 1200);
    *token.0.lock().unwrap() = later.clone();
    renew_and_watch(&d, &s, &links, &relay.url(), || {
        links.uplinks_renewed_to(&later)
            && logs.has("uplink renewed in band with the refreshed entitlement")
    })
    .await;
    assert_eq!(links.authentications(&relay.url()), 1, "no new socket");
    d.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fail_closed_state_ends_every_uplink_task_while_the_daemon_runs() {
    let relay = PenRelay::spawn(&[]);
    let s = scratch(&[relay.url()]);
    let logs = Logs::default();
    let l = lane(link_options(None));
    let links = Arc::clone(l.links());
    let mut o = options(&s, false, &logs);
    o.signout_every = Duration::from_millis(50);
    let d = start(o, &[&l]).await;
    until("uplink up", || d.core.relays().uplink_state() == "up").await;
    std::fs::write(s.home.path(SIGNOUT_PENDING_FILE), b"").unwrap();
    until("failed closed", || d.core.fail_closed().is_some()).await;
    until("uplink tasks ended", || links.running_tasks() == 0).await;
    assert_eq!(d.core.relays().uplink_state(), "fail-closed");
    // a relay change is refused once failed closed (the server refuses the op; the links refuse it too)
    let err = links
        .set_relays(&d.core, &[relay.url(), dead_url()])
        .await
        .unwrap_err();
    assert!(err.starts_with("this node failed closed: "), "{err}");
    assert_eq!(
        s.home.load_config().unwrap().relay_list(),
        vec![relay.url()]
    );
    d.stop().await;
}
