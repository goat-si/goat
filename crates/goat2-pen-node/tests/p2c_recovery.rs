//! P2-C relay recovery, live against Go \`relay serve --plain\`: a node whose configured relay is gone opens fallback
//! uplinks on this build's other relays after three failed checks (the checks run on an injected clock), learns the
//! relay a member answered on, closes the other fallbacks once a learned uplink is up, and reopens the learned relay
//! after a restart; a learned file of another configured list, or a relay off the list, is never used, and a relay
//! change forgets what was learned.
#![cfg(unix)]

#[path = "p2c_support.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::clock::{ManualClock, SharedClock};
use goat2_pen_node::links::plan::LEARNED_RELAYS_FILE;
use support::*;

const CHECK: Duration = Duration::from_secs(10);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fallback_after_three_failed_checks_then_learn_close_the_rest_and_reopen_after_a_restart() {
    let (b, c) = (GoRelay::spawn(&[]), GoRelay::spawn(&[]));
    let a = dead_url();
    let s = scratch(std::slice::from_ref(&a));
    let logs = Logs::default();
    let clock = ManualClock::new();
    let opts = || {
        let mut o = link_options(Some(Arc::clone(&clock) as SharedClock));
        o.fallback_relays = Some(vec![a.clone(), b.url(), c.url()]);
        o
    };
    let l = lane(opts());
    let links = Arc::clone(l.links());
    let d = start(options(&s, false, &logs), &[&l]).await;
    let mut ticks = links.recovery_ticks();
    // the wake loop and the recovery loop each wait on the clock
    for n in 1..=2 {
        clock.wait_for_sleepers(2).await;
        clock.advance(CHECK);
        count(&mut ticks, n).await;
        assert_eq!(
            relays(&d.core).len(),
            1,
            "no fallback before the third failed check"
        );
    }
    clock.wait_for_sleepers(2).await;
    clock.advance(CHECK);
    count(&mut ticks, 3).await;
    assert!(logs.has(&format!(
        "no relay uplink up for 30s; also dialing this build's relays [{} {}]",
        b.url(),
        c.url()
    )));
    until("fallbacks up", || {
        relays(&d.core)
            == vec![
                (a.clone(), "connecting".into(), String::new()),
                (b.url(), "up".into(), "fallback".into()),
                (c.url(), "up".into(), "fallback".into()),
            ]
    })
    .await;
    // a member answered on b: learned, written under the configured list
    links.note_member_relay(&b.url());
    assert!(logs.has(&format!(
        "{}: a member answered on this relay; keeping an uplink on it (learned)",
        b.url()
    )));
    assert_eq!(links.learned(), vec![b.url()]);
    let file = std::fs::read_to_string(s.home.path(LEARNED_RELAYS_FILE)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"relays": [b.url()], "configured": [a.clone()]})
    );
    // a relay off the list, or the direct label, is never learned
    links.note_member_relay("http://127.0.0.1:1");
    links.note_member_relay("direct");
    assert_eq!(links.learned(), vec![b.url()]);
    // the next check sees a learned uplink up: the remaining fallback closes
    clock.wait_for_sleepers(2).await;
    clock.advance(CHECK);
    count(&mut ticks, 4).await;
    until("fallback closed", || {
        relays(&d.core)
            == vec![
                (a.clone(), "connecting".into(), String::new()),
                (b.url(), "up".into(), "learned".into()),
            ]
    })
    .await;
    d.stop().await;
    assert_eq!(links.running_tasks(), 0);

    // a restart reopens the learned relay at once
    let l2 = lane(opts());
    let d = start(options(&s, false, &logs), &[&l2]).await;
    until("learned up after the restart", || {
        state_of(&d.core, &b.url()) == "up"
    })
    .await;
    assert_eq!(relays(&d.core)[1].2, "learned");
    // an explicit relay change forgets what was learned
    l2.links()
        .set_relays(&d.core, &[a.clone(), c.url()])
        .unwrap();
    assert!(l2.links().learned().is_empty());
    assert!(!s.home.path(LEARNED_RELAYS_FILE).exists());
    until("b gone", || relays(&d.core).iter().all(|r| r.0 != b.url())).await;
    d.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn learned_relays_of_another_configured_list_or_off_the_list_are_never_dialed() {
    let b = GoRelay::spawn(&[]);
    let a = dead_url();
    let s = scratch(std::slice::from_ref(&a));
    let logs = Logs::default();
    // learned under another configured list: forgotten at start
    goat2_pen_node::links::plan::save_learned(
        &s.home,
        &[b.url()],
        &["https://other.example".into()],
    )
    .unwrap();
    let clock = ManualClock::new();
    let mut o = link_options(Some(Arc::clone(&clock) as SharedClock));
    o.fallback_relays = Some(vec![a.clone(), b.url()]);
    let l = lane(o);
    let d = start(options(&s, false, &logs), &[&l]).await;
    assert!(
        logs.has("relays-learned.json: learned under other configured relays; forgetting them")
    );
    assert_eq!(
        relays(&d.core),
        vec![(a.clone(), "connecting".into(), String::new())]
    );
    d.stop().await;

    // a tampered file under the right list naming a relay off the list: filtered on every use
    goat2_pen_node::links::plan::save_learned(
        &s.home,
        &["https://evil.example".into()],
        std::slice::from_ref(&a),
    )
    .unwrap();
    let clock = ManualClock::new();
    let mut o = link_options(Some(Arc::clone(&clock) as SharedClock));
    o.fallback_relays = Some(vec![a.clone(), b.url()]);
    let l = lane(o);
    let d = start(options(&s, false, &logs), &[&l]).await;
    assert_eq!(
        relays(&d.core),
        vec![(a.clone(), "connecting".into(), String::new())]
    );
    d.stop().await;

    // a node on a private relay (none of its relays on the list) never falls back
    let p = scratch(&[dead_url()]);
    let clock = ManualClock::new();
    let mut o = link_options(Some(Arc::clone(&clock) as SharedClock));
    o.fallback_relays = Some(vec![b.url()]);
    let l = lane(o);
    let links = Arc::clone(l.links());
    let d = start(options(&p, false, &logs), &[&l]).await;
    let mut ticks = links.recovery_ticks();
    for n in 1..=4 {
        clock.wait_for_sleepers(2).await;
        clock.advance(CHECK);
        count(&mut ticks, n).await;
    }
    assert_eq!(relays(&d.core).len(), 1);
    links.note_member_relay(&b.url());
    assert!(links.learned().is_empty());
    d.stop().await;
}
