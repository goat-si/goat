//! Perf-R7: a healthy or deliberately stopped Pen is probed at an idle cadence; a failed probe brings back the
//! full cadence, and `PenSupervisor::probe_now` probes at once (docs/design/devlog/2026-12-12-perf-r7-host-idle-timers.md).
//! Public API only, so it lives outside `src/` (goat2-host-src-lines).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use goat2_host::pen_supervisor::{
    BoxFuture, ExternalPenStatus, HealthProbe, PenHealthState, PenProcess, PenSupervisor,
    ProcessSpawner, SupervisorConfig,
};
use goat2_host_testkit as _;
use goat2_mesh::pen::PenChannel;

const VERSION: &str = "pen 0.1.0-nightly.20261205.6";
const MINUTE: Duration = Duration::from_secs(60);

/// Lets the paused clock run `d` forward, firing every timer due on the way.
async fn run_for(d: Duration) {
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
    tokio::time::sleep(d).await;
}

struct CountingProbe {
    alive: AtomicBool,
    checks: AtomicUsize,
}

impl CountingProbe {
    fn new(alive: bool) -> Arc<Self> {
        Arc::new(Self {
            alive: AtomicBool::new(alive),
            checks: AtomicUsize::new(0),
        })
    }
    fn checks(&self) -> usize {
        self.checks.load(Ordering::SeqCst)
    }
}

impl HealthProbe for CountingProbe {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        let ok = self.alive.load(Ordering::SeqCst);
        Box::pin(async move { if ok { Ok(()) } else { Err("down".into()) } })
    }
    fn status(&self) -> BoxFuture<'_, Result<ExternalPenStatus, String>> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        let ok = self.alive.load(Ordering::SeqCst);
        Box::pin(async move {
            if ok {
                Ok(ExternalPenStatus {
                    version: Some(VERSION.into()),
                    pid: Some(77),
                    features: None,
                })
            } else {
                Err("down".into())
            }
        })
    }
}

struct NoSpawn;

impl ProcessSpawner for NoSpawn {
    fn spawn(&self, _config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
        Err("no spawn in this test".into())
    }
}

fn config(pen_home: &Path) -> SupervisorConfig {
    // Production cadence: a probe every 5 s, two failures in a row restart.
    let mut cfg = SupervisorConfig::new("/bin/pen".into(), pen_home.into(), PenChannel::Release);
    cfg.bundled_version = Some(VERSION.into());
    cfg
}

async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_healthy_external_pen_is_probed_at_the_idle_cadence_and_a_wedge_is_still_confirmed_one_interval_apart()
 {
    let dir = tempfile::tempdir().unwrap();
    let probe = CountingProbe::new(true);
    let sup = PenSupervisor::start_with_spawner_and_probe(
        config(dir.path()),
        Arc::new(NoSpawn),
        probe.clone(),
    );
    let mut rx = sup.subscribe();
    while !(rx.borrow().external && rx.borrow().state == PenHealthState::Healthy) {
        rx.changed().await.unwrap();
    }

    // Before Perf-R7: one probe every 5 s, 12 a minute. Now three at 5 s, then one every 30 s.
    let start = probe.checks();
    run_for(MINUTE).await;
    let healthy_minute = probe.checks() - start;
    assert!(
        (4..=5).contains(&healthy_minute),
        "{healthy_minute} probes in a healthy minute"
    );
    let start = probe.checks();
    run_for(MINUTE).await;
    assert_eq!(probe.checks() - start, 2, "an idle minute is two probes");

    // probe_now cuts the idle wait at once.
    let start = probe.checks();
    sup.probe_now();
    settle().await;
    assert_eq!(probe.checks() - start, 1);

    // The daemon wedges: the first failed probe (here woken at once; probes are never closer than one interval)
    // brings back the 5 s cadence, so the second failure, and the fall-through to a managed child, come one
    // interval later.
    run_for(Duration::from_secs(10)).await;
    probe.alive.store(false, Ordering::SeqCst);
    let wedged_at = tokio::time::Instant::now();
    sup.probe_now();
    while rx.borrow().external {
        rx.changed().await.unwrap();
    }
    assert_eq!(wedged_at.elapsed(), Duration::from_secs(5));
    sup.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_stopped_pen_in_standby_backs_off_and_probe_now_attaches_a_returning_pen_at_once() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("down"), "manual\n").unwrap();
    let probe = CountingProbe::new(false);
    let sup = PenSupervisor::start_with_spawner_and_probe(
        config(dir.path()),
        Arc::new(NoSpawn),
        probe.clone(),
    );
    let mut rx = sup.subscribe();
    while rx.borrow().state != PenHealthState::Stopped {
        rx.changed().await.unwrap();
    }
    settle().await;

    let start = probe.checks();
    run_for(MINUTE * 2).await;
    let standby = probe.checks() - start;
    // Before Perf-R7: 24 probes in two minutes.
    assert!(
        (5..=6).contains(&standby),
        "{standby} standby probes in two minutes"
    );

    // The person starts Pen again (goat2-pen up) and the host's Pen service tells the supervisor.
    probe.alive.store(true, Ordering::SeqCst);
    std::fs::remove_file(dir.path().join("down")).unwrap();
    let start = tokio::time::Instant::now();
    sup.probe_now();
    while !(rx.borrow().external && rx.borrow().state == PenHealthState::Healthy) {
        rx.changed().await.unwrap();
    }
    assert_eq!(start.elapsed(), Duration::ZERO);
    sup.stop().await;
}
