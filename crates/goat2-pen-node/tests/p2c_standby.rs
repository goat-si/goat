//! Standby uplinks of a node, live over `relay serve --plain` behind fronts that count connections and read how each ended, with the links'
//! timers on an injected clock: none while a primary is up or only blips, open after an outage of 30 s and the jitter,
//! closed with 1000 once a primary held for 60 s.
#![cfg(unix)]

#[path = "standby_support.rs"]
mod front;
#[path = "p2c_support.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use front::Front;
use goat2_pen_net::clock::{ManualClock, SharedClock, fixed_jitter};
use goat2_pen_node::standby::set_relay_role;
use goat2_pen_proto::relay_roles::RelayRole;
use support::*;

const SEC: Duration = Duration::from_secs(1);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn standby_uplinks_open_only_in_a_lasting_outage_and_close_1000_once_a_primary_holds() {
    let relays_behind = [
        PenRelay::spawn(&[]),
        PenRelay::spawn(&[]),
        PenRelay::spawn(&[]),
    ];
    let (p, s, t) = (
        Front::start(&relays_behind[0].url()).await,
        Front::start(&relays_behind[1].url()).await,
        Front::start(&relays_behind[2].url()).await,
    );
    let home = scratch(&[p.url.clone(), s.url.clone()]);
    for standby in [&s, &t] {
        assert!(set_relay_role(&home.home, &standby.url, RelayRole::Standby).unwrap());
    }
    let clock = ManualClock::new();
    let mut o = link_options(Some(Arc::clone(&clock) as SharedClock));
    // half of the 10 s jitter: standby uplinks open 35 s into an outage
    o.net.jitter = fixed_jitter(500);
    // t is a standby relay of this build's list that the node does not name
    o.fallback_relays = Some(vec![p.url.clone(), t.url.clone()]);
    let l = lane(o);
    let links = Arc::clone(l.links());
    let logs = Logs::default();
    let d = start(options(&home, false, &logs), &[&l]).await;
    let core = Arc::clone(&d.core);
    let up = || state_of(&core, &p.url) == "up";
    let listed = |uplink: &str| {
        vec![
            (p.url.clone(), uplink.to_owned(), String::new()),
            (s.url.clone(), "standby".into(), String::new()),
        ]
    };
    until("the primary is up", up).await;
    assert_eq!(relays(&core), listed("up"), "listed, not connected");

    // healthy for an hour, and a member answering on the unnamed standby teaches nothing
    clock.advance(3600 * SEC);
    links.note_member_relay(&t.url);
    assert!(links.learned().is_empty());

    // a blip of 29 s, then another hour (the wake, recovery and standby timers wait on the clock)
    p.down();
    until("the blip is seen", || !up()).await;
    sleepers(&clock, 3).await;
    clock.advance(29 * SEC);
    p.back();
    until("the primary is back", up).await;
    clock.advance(3600 * SEC);
    assert_eq!(relays(&core), listed("up"));
    assert_eq!((s.dials(), t.dials()), (0, 0));

    // an outage: nothing at 34 s, the standby relays at 35 s
    p.down();
    until("the outage is seen", || !up()).await;
    sleepers(&clock, 3).await;
    clock.advance(34 * SEC);
    sleepers(&clock, 3).await;
    assert_eq!(relays(&core), listed("connecting"));
    assert!(!links.standby_open());
    clock.advance(SEC);
    until("the standby relays are up", || {
        state_of(&core, &s.url) == "up" && state_of(&core, &t.url) == "up"
    })
    .await;
    assert_eq!((s.dials(), t.dials()), (1, 1));
    assert!(links.standby_open());

    // the primary comes back: the standby uplinks stay for 60 s, then close cleanly
    p.back();
    until("the primary is back", up).await;
    sleepers(&clock, 3).await;
    clock.advance(59 * SEC);
    sleepers(&clock, 3).await;
    assert_eq!(state_of(&core, &s.url), "up");
    assert!(s.closes().is_empty());
    clock.advance(SEC);
    until("the standby uplinks closed", || {
        s.closes() == [1000] && t.closes() == [1000]
    })
    .await;
    assert_eq!(relays(&core), listed("up"));
    assert_eq!((s.dials(), t.dials()), (1, 1));

    // the same list with the role taken back: the relay becomes a primary and connects
    assert!(set_relay_role(&home.home, &s.url, RelayRole::Primary).unwrap());
    links
        .set_relays(&core, &[p.url.clone(), s.url.clone()])
        .await
        .unwrap();
    until("both primaries are up", || {
        up() && state_of(&core, &s.url) == "up"
    })
    .await;
    d.stop().await;
    assert_eq!(links.running_tasks(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_renewal_under_way_ends_with_the_standby_uplink_it_renews() {
    let signer = Signer::new();
    let key = signer.key_flag();
    let flags = ["--require-entitlement", "--entitlement-key", key.as_str()];
    let relays = [PenRelay::spawn(&flags), PenRelay::spawn(&flags)];
    let p = Front::start(&relays[0].url()).await;
    let s = Front::start(&relays[1].url()).await;
    p.down();
    let home = scratch(&[p.url.clone(), s.url.clone()]);
    set_relay_role(&home.home, &s.url, RelayRole::Standby).unwrap();
    let clock = ManualClock::new();
    let node = home.identity().node_id();
    let token = Arc::new(TestToken(signer.token(&node, 1200).into()));
    let mut o = link_options(Some(Arc::clone(&clock) as SharedClock));
    o.net.jitter = fixed_jitter(0);
    o.entitlement = Some(Arc::clone(&token) as _);
    let l = lane(o);
    let links = Arc::clone(l.links());
    let logs = Logs::default();
    let d = start(options(&home, false, &logs), &[&l]).await;
    // the wake and standby timers
    sleepers(&clock, 2).await;
    clock.advance(30 * SEC);
    until("the standby is up", || state_of(&d.core, &s.url) == "up").await;
    p.back();
    until("the primary is up", || state_of(&d.core, &p.url) == "up").await;
    sleepers(&clock, 2).await;
    clock.advance(45 * SEC);

    // 15 s before the close comes a token with an earlier end, which a relay takes on a new socket only: the primary's
    // uplink is renewed, the standby's new socket hears nothing
    s.stall();
    *token.0.lock().unwrap() = signer.token(&node, 600);
    links.renew_uplinks();
    // the primary's renewal is taken, then the gap before the next one waits on the clock
    until("the primary's uplink was renewed", || {
        logs.has("uplink renewed with")
    })
    .await;
    sleepers(&clock, 3).await;
    clock.advance(3 * SEC);
    until("the standby's renewal is under way", || s.dials() == 2).await;
    sleepers(&clock, 3).await;
    clock.advance(12 * SEC);
    until("only the primary's uplink still runs", || {
        links.running_tasks() == 1
    })
    .await;
    assert_eq!(state_of(&d.core, &s.url), "standby");
    d.stop().await;
}
