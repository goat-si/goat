//! Perf-R7: with no observer and nothing linked, a session's background loops (idle reaper,
//! unlinked probes, relay sampling) take no timer wakeups; an observer wakes them at once
//! (docs/design/devlog/2026-12-12-perf-r7-host-idle-timers.md).

use super::*;

const MINUTE: Duration = Duration::from_secs(60);

/// Lets the paused clock run `d` forward, firing every timer due on the way.
async fn run_for(d: Duration) {
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
    tokio::time::sleep(d).await;
}

fn session(dir: &std::path::Path) -> (Arc<PenLinks>, PenNode) {
    let node = PenNode::locate(Some(dir.to_str().unwrap()), dir, dir, PenChannel::Dev);
    let links = PenLinks::with_transport(
        Arc::new(PenServiceTransport::new(node.clone(), dir.join("pen"))),
        "self".into(),
        RemoteLinks::new(),
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
        None,
    );
    (links, node)
}

fn wakes(links: &PenLinks) -> u64 {
    links.timer_wakes.load(Ordering::Relaxed)
}

fn samples(links: &PenLinks) -> u64 {
    links.relay_samples.load(Ordering::Relaxed)
}

async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_unobserved_session_takes_no_timer_wakeups_and_an_observer_wakes_it_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (links, node) = session(dir.path());
    let relay = tokio::spawn(relay_sample_loop(Arc::downgrade(&links), node));

    // Before Perf-R7 the 30 s reaper, the 15 s unlinked probe and the 2 min relay sample woke this
    // headless, unlinked session on fixed timers.
    run_for(MINUTE).await;
    assert_eq!(wakes(&links), 0, "an unobserved session woke on a timer");
    assert_eq!(samples(&links), 0, "nobody can see the relay figure");

    // An observer (a fleet feed, a paired phone) gets a relay sample at once.
    let start = tokio::time::Instant::now();
    let observer = links.acquire_observer();
    settle().await;
    assert_eq!(samples(&links), 1);
    assert_eq!(start.elapsed(), Duration::ZERO);

    // While observed, the unlinked probe keeps its 15 s sweep.
    let before = wakes(&links);
    run_for(MINUTE).await;
    let observed = wakes(&links) - before;
    assert!(
        (3..=4).contains(&observed),
        "{observed} wakeups in an observed minute"
    );

    // The observer leaves: at most the relay timer fires once more to find nobody, then nothing.
    drop(observer);
    settle().await;
    let before = wakes(&links);
    run_for(MINUTE * 3).await;
    assert!(wakes(&links) - before <= 1);
    let before = wakes(&links);
    run_for(MINUTE).await;
    assert_eq!(
        wakes(&links) - before,
        0,
        "an unobserved session woke on a timer"
    );
    relay.abort();
    links.stop();
}

#[tokio::test(start_paused = true)]
async fn a_host_hold_alone_makes_the_session_observed_and_sweeps_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (links, _node) = session(dir.path());
    run_for(MINUTE).await;
    assert_eq!(links.probe_sweeps.load(Ordering::Relaxed), 0);
    let start = tokio::time::Instant::now();
    links.hold_machine("held-device");
    settle().await;
    assert_eq!(links.probe_sweeps.load(Ordering::Relaxed), 1);
    assert_eq!(start.elapsed(), Duration::ZERO);
    links.stop();
}
