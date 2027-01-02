use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::oneshot;

enum MockBehavior {
    SpawnError(String),
    ExitImmediately(PenExitInfo),
    RunUntilTerminated {
        pid: u32,
        healthy: Arc<AtomicBool>,
        terminated: Arc<AtomicBool>,
    },
    RunUntilExit {
        pid: u32,
        exit_rx: oneshot::Receiver<PenExitInfo>,
        terminated: Arc<AtomicBool>,
    },
}

struct MockProcess {
    pid: Option<u32>,
    healthy: Arc<AtomicBool>,
    terminated: Arc<AtomicBool>,
    exit_rx: Option<oneshot::Receiver<PenExitInfo>>,
    exit_tx: Option<oneshot::Sender<PenExitInfo>>,
}

impl PenProcess for MockProcess {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>> {
        Box::pin(async move {
            if let Some(rx) = self.exit_rx.as_mut() {
                let info = rx.await.unwrap_or(PenExitInfo {
                    code: None,
                    reason: "channel closed".into(),
                    stderr_tail: None,
                });
                self.exit_rx = None;
                info
            } else {
                std::future::pending().await
            }
        })
    }

    fn probe_health(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        let ok = self.healthy.load(Ordering::SeqCst);
        Box::pin(async move { ok })
    }

    fn terminate(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.terminated.store(true, Ordering::SeqCst);
        if let Some(tx) = self.exit_tx.take() {
            let _ = tx.send(PenExitInfo {
                code: Some(0),
                reason: "terminated".into(),
                stderr_tail: None,
            });
        }
        Box::pin(async {})
    }
}

struct MockSpawner {
    script: Mutex<VecDeque<MockBehavior>>,
    spawns: AtomicUsize,
    envs: Mutex<Vec<Vec<(String, String)>>>,
}

impl MockSpawner {
    fn new(behaviors: Vec<MockBehavior>) -> Self {
        Self {
            script: Mutex::new(behaviors.into()),
            spawns: AtomicUsize::new(0),
            envs: Mutex::new(Vec::new()),
        }
    }
}

impl ProcessSpawner for MockSpawner {
    fn spawn(&self, config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
        self.spawns.fetch_add(1, Ordering::SeqCst);
        self.envs.lock().unwrap().push(config.extra_env.clone());
        let next = self.script.lock().unwrap().pop_front();
        match next {
            Some(MockBehavior::SpawnError(msg)) => Err(msg),
            Some(MockBehavior::ExitImmediately(info)) => {
                let (tx, rx) = oneshot::channel();
                let _ = tx.send(info);
                Ok(Box::new(MockProcess {
                    pid: Some(1001),
                    healthy: Arc::new(AtomicBool::new(true)),
                    terminated: Arc::new(AtomicBool::new(false)),
                    exit_rx: Some(rx),
                    exit_tx: None,
                }))
            }
            Some(MockBehavior::RunUntilTerminated {
                pid,
                healthy,
                terminated,
            }) => {
                let (tx, rx) = oneshot::channel();
                Ok(Box::new(MockProcess {
                    pid: Some(pid),
                    healthy,
                    terminated,
                    exit_rx: Some(rx),
                    exit_tx: Some(tx),
                }))
            }
            Some(MockBehavior::RunUntilExit {
                pid,
                exit_rx,
                terminated,
            }) => Ok(Box::new(MockProcess {
                pid: Some(pid),
                healthy: Arc::new(AtomicBool::new(true)),
                terminated,
                exit_rx: Some(exit_rx),
                exit_tx: None,
            })),
            None => {
                let (tx, rx) = oneshot::channel();
                Ok(Box::new(MockProcess {
                    pid: Some(9999),
                    healthy: Arc::new(AtomicBool::new(true)),
                    terminated: Arc::new(AtomicBool::new(false)),
                    exit_rx: Some(rx),
                    exit_tx: Some(tx),
                }))
            }
        }
    }
}

async fn wait_for_snapshot(
    rx: &mut watch::Receiver<PenHealthSnapshot>,
    timeout: Duration,
    pred: impl Fn(&PenHealthSnapshot) -> bool,
) -> PenHealthSnapshot {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let current = rx.borrow().clone();
        if pred(&current) {
            return current;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for snapshot condition; last={current:?}"
        );
        tokio::time::timeout(remaining, rx.changed())
            .await
            .expect("watch update before deadline")
            .expect("supervisor watch open");
    }
}

#[tokio::test]
async fn every_spawn_reads_the_spawn_environment_again() {
    let healthy = Arc::new(AtomicBool::new(true));
    let terminated = Arc::new(AtomicBool::new(false));
    let spawner = Arc::new(MockSpawner::new(vec![
        MockBehavior::ExitImmediately(PenExitInfo {
            code: Some(1),
            reason: "crash".into(),
            stderr_tail: None,
        }),
        MockBehavior::RunUntilTerminated {
            pid: 77,
            healthy: healthy.clone(),
            terminated: terminated.clone(),
        },
    ]));
    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        PathBuf::from("/tmp/pen-test"),
        PenChannel::Release,
    );
    cfg.initial_backoff = Duration::from_millis(15);
    cfg.health_probe_interval = Duration::from_millis(15);
    cfg.extra_env = vec![("FIXED".into(), "1".into())];
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = reads.clone();
    cfg.spawn_env = Some(SpawnEnv(Arc::new(move || {
        let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
        vec![("GOAT2_PEN_DIRECT".into(), format!("read-{n}"))]
    })));
    let sup = PenSupervisor::start_with_spawner(cfg, spawner.clone());
    let mut rx = sup.subscribe();
    wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.pid == Some(77)
    })
    .await;
    let envs = spawner.envs.lock().unwrap().clone();
    let direct = |env: &Vec<(String, String)>| {
        env.iter()
            .filter(|(k, _)| k == "GOAT2_PEN_DIRECT")
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(envs.len(), 2);
    assert_eq!(direct(&envs[0]), vec!["read-1".to_owned()]);
    assert_eq!(
        direct(&envs[1]),
        vec!["read-2".to_owned()],
        "a restart reads the environment again (slice 2a review r1)"
    );
    assert!(
        envs.iter()
            .all(|e| e.contains(&("FIXED".into(), "1".into())))
    );
    sup.stop().await;
}

#[tokio::test]
async fn supervisor_restarts_with_backoff_degrades_and_recovers_on_healthy_process() {
    let healthy = Arc::new(AtomicBool::new(true));
    let terminated = Arc::new(AtomicBool::new(false));
    let spawner = Arc::new(MockSpawner::new(vec![
        MockBehavior::SpawnError("missing binary".into()),
        MockBehavior::ExitImmediately(PenExitInfo {
            code: Some(1),
            reason: "crash 1".into(),
            stderr_tail: None,
        }),
        MockBehavior::RunUntilTerminated {
            pid: 4242,
            healthy: healthy.clone(),
            terminated: terminated.clone(),
        },
    ]));

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        PathBuf::from("/tmp/pen-test"),
        PenChannel::Release,
    );
    cfg.initial_backoff = Duration::from_millis(15);
    cfg.max_backoff = Duration::from_millis(60);
    cfg.stable_run_threshold = Duration::from_millis(40);
    cfg.max_consecutive_rapid_crashes = 2;
    cfg.health_probe_interval = Duration::from_millis(15);

    let sup = PenSupervisor::start_with_spawner(cfg, spawner.clone());
    let mut rx = sup.subscribe();

    // Wait until third spawn stabilizes and resets consecutive_failures after stable_run_threshold.
    let snap = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy
            && s.pid == Some(4242)
            && s.restart_count == 2
            && s.consecutive_failures == 0
    })
    .await;
    assert_eq!(snap.pid, Some(4242));
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 3);

    // Flip health probe false -> transitions to Degraded, terminates the wedged child,
    // increments restart_count, and recovers on the next child (pid 9999).
    healthy.store(false, Ordering::SeqCst);
    let degraded = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Degraded && s.pid == Some(4242)
    })
    .await;
    assert_eq!(degraded.state, PenHealthState::Degraded);

    let recovered = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.pid == Some(9999)
    })
    .await;
    assert!(terminated.load(Ordering::SeqCst));
    assert_eq!(recovered.restart_count, 3);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 4);
    let last_exit = recovered
        .last_exit
        .as_ref()
        .expect("recorded wedged termination exit info");
    assert_eq!(last_exit.code, None);
    assert!(
        last_exit.reason.contains("wedged"),
        "unexpected exit reason: {}",
        last_exit.reason
    );

    // Graceful stop terminates and reaps the replacement mock process.
    sup.stop().await;
    assert_eq!(rx.borrow().state, PenHealthState::Stopped);
    assert_eq!(rx.borrow().pid, None);
}

/// Real child process supervision test following the fake-child readiness rule:
/// waits up to 10s for the child's ready file before arming any short stop/reap deadline.
#[cfg(unix)]
#[tokio::test]
async fn supervisor_manages_and_reaps_real_child_process() {
    let dir = tempfile::tempdir().unwrap();
    let ready_file = dir.path().join("child.ready");
    let script = format!(
        "echo ready > '{}'; trap 'exit 0' TERM INT; while true; do sleep 1; done",
        ready_file.display()
    );

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/bin/sh"),
        dir.path().join("pen"),
        PenChannel::Release,
    );
    cfg.extra_args = vec!["-c".into(), script];
    cfg.initial_backoff = Duration::from_millis(50);
    cfg.max_backoff = Duration::from_millis(200);
    cfg.health_probe_interval = Duration::from_millis(25);
    cfg.graceful_stop_timeout = Duration::from_secs(2);

    let sup = PenSupervisor::start_with_spawner(cfg, Arc::new(RealProcessSpawner::raw()));
    let mut rx = sup.subscribe();

    // Wait (bounded up to 10s) for child readiness proof before arming any short deadline.
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ready_file.is_file() {
        assert!(
            tokio::time::Instant::now() < ready_deadline,
            "fake child did not write ready file within 10s"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let healthy = wait_for_snapshot(&mut rx, Duration::from_secs(2), |s| {
        s.state == PenHealthState::Healthy && s.pid.is_some()
    })
    .await;
    let child_pid = healthy.pid.expect("running child pid");

    // Graceful stop must terminate and reap the child promptly.
    tokio::time::timeout(Duration::from_secs(5), sup.stop())
        .await
        .expect("supervisor stop completes within deadline");

    assert_eq!(rx.borrow().state, PenHealthState::Stopped);
    assert_eq!(rx.borrow().pid, None);

    // Verify the OS process is actually gone (reaped, not a zombie).
    assert_eq!(
        goat2_host_service::host_process::process_gone(child_pid),
        Some(true)
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeMode {
    Healthy,
    Failing,
    Hung,
}

struct ToggleProbe {
    mode: Mutex<ProbeMode>,
}

impl ToggleProbe {
    fn new(mode: ProbeMode) -> Self {
        Self {
            mode: Mutex::new(mode),
        }
    }

    fn set(&self, mode: ProbeMode) {
        *self.mode.lock().unwrap() = mode;
    }
}

impl HealthProbe for ToggleProbe {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        let mode = *self.mode.lock().unwrap();
        Box::pin(async move {
            match mode {
                ProbeMode::Healthy => Ok(()),
                ProbeMode::Failing => Err("control socket refused".into()),
                ProbeMode::Hung => {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    Ok(())
                }
            }
        })
    }
}

struct FailNextProbe {
    remaining_failures: AtomicUsize,
    total_failures: AtomicUsize,
    total_successes: AtomicUsize,
}

impl FailNextProbe {
    fn new(initial_failures: usize) -> Self {
        Self {
            remaining_failures: AtomicUsize::new(initial_failures),
            total_failures: AtomicUsize::new(0),
            total_successes: AtomicUsize::new(0),
        }
    }

    fn fail_next(&self, count: usize) {
        self.remaining_failures.store(count, Ordering::SeqCst);
    }
}

impl HealthProbe for FailNextProbe {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        let should_fail = self
            .remaining_failures
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
        Box::pin(async move {
            if should_fail {
                self.total_failures.fetch_add(1, Ordering::SeqCst);
                Err("transient probe failure".into())
            } else {
                self.total_successes.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        })
    }
}

#[tokio::test]
async fn transient_probe_failure_below_threshold_recovers_without_restart() {
    let healthy_proc = Arc::new(AtomicBool::new(true));
    let terminated = Arc::new(AtomicBool::new(false));
    let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::RunUntilTerminated {
        pid: 7777,
        healthy: healthy_proc,
        terminated: terminated.clone(),
    }]));
    // One initial failure prevents attaching to a pre-existing external daemon, then probes pass.
    let probe = Arc::new(FailNextProbe::new(1));

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        PathBuf::from("/tmp/pen-transient-probe-test"),
        PenChannel::Release,
    );
    cfg.health_probe_interval = Duration::from_millis(15);
    cfg.health_probe_timeout = Duration::from_millis(30);
    cfg.unhealthy_threshold = 2;

    let sup = PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), probe.clone());
    let mut rx = sup.subscribe();

    let healthy = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.pid == Some(7777)
    })
    .await;
    assert!(!healthy.external);
    assert_eq!(healthy.restart_count, 0);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

    // Inject a single transient probe failure (< unhealthy_threshold == 2).
    let failures_before = probe.total_failures.load(Ordering::SeqCst);
    let successes_before = probe.total_successes.load(Ordering::SeqCst);
    probe.fail_next(1);

    // Wait until the single failure occurs and a subsequent probe succeeds again.
    let recovered = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy
            && s.pid == Some(7777)
            && probe.total_failures.load(Ordering::SeqCst) > failures_before
            && probe.total_successes.load(Ordering::SeqCst) > successes_before
    })
    .await;
    assert!(!terminated.load(Ordering::SeqCst));
    assert_eq!(recovered.restart_count, 0);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

    sup.stop().await;
    assert!(terminated.load(Ordering::SeqCst));
}

#[tokio::test]
async fn sustained_hung_probe_degrades_restarts_and_recovers_on_replacement_child() {
    let terminated_first = Arc::new(AtomicBool::new(false));
    let terminated_second = Arc::new(AtomicBool::new(false));
    let spawner = Arc::new(MockSpawner::new(vec![
        MockBehavior::RunUntilTerminated {
            pid: 7777,
            healthy: Arc::new(AtomicBool::new(true)),
            terminated: terminated_first.clone(),
        },
        MockBehavior::RunUntilTerminated {
            pid: 7778,
            healthy: Arc::new(AtomicBool::new(true)),
            terminated: terminated_second.clone(),
        },
    ]));
    // Start with Failing so supervisor does not attach to a pre-existing external daemon.
    let probe = Arc::new(ToggleProbe::new(ProbeMode::Failing));

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        PathBuf::from("/tmp/pen-probe-test"),
        PenChannel::Release,
    );
    cfg.initial_backoff = Duration::from_millis(25);
    cfg.max_backoff = Duration::from_millis(100);
    cfg.stable_run_threshold = Duration::from_secs(10);
    cfg.health_probe_interval = Duration::from_millis(20);
    cfg.health_probe_timeout = Duration::from_millis(30);
    cfg.unhealthy_threshold = 2;

    let sup = PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), probe.clone());
    let mut rx = sup.subscribe();

    // Wait until first child is spawned, then allow health probes to pass.
    wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| s.pid == Some(7777)).await;
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);
    probe.set(ProbeMode::Healthy);

    let healthy = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.pid == Some(7777)
    })
    .await;
    assert!(!healthy.external);

    // Sustained hung probe (>= unhealthy_threshold) -> Degraded, terminate wedged child,
    // apply bounded backoff, and spawn a fresh replacement child.
    probe.set(ProbeMode::Hung);
    let degraded = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Degraded && s.pid == Some(7777)
    })
    .await;
    assert_eq!(degraded.restart_count, 0);

    let backoff = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Backoff && s.restart_count == 1
    })
    .await;
    assert!(terminated_first.load(Ordering::SeqCst));
    assert_eq!(backoff.pid, None);
    assert_eq!(backoff.consecutive_failures, 1);
    assert_eq!(backoff.next_retry_ms, Some(25));
    let exit = backoff.last_exit.as_ref().expect("wedged exit info");
    assert_eq!(exit.code, None);
    assert!(
        exit.reason.contains("2 consecutive failed health probes"),
        "unexpected exit reason: {}",
        exit.reason
    );

    // Wait for the replacement child to spawn, then let its probes succeed.
    wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| s.pid == Some(7778)).await;
    probe.set(ProbeMode::Healthy);

    let recovered = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.pid == Some(7778)
    })
    .await;
    assert_eq!(recovered.restart_count, 1);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 2);
    assert!(!terminated_second.load(Ordering::SeqCst));

    sup.stop().await;
    assert!(terminated_second.load(Ordering::SeqCst));
    assert_eq!(rx.borrow().state, PenHealthState::Stopped);
}

#[tokio::test]
async fn repeated_wedged_children_escalate_failures_and_cap_exponential_backoff() {
    let mut terminated_flags = Vec::new();
    let mut behaviors = Vec::new();
    for idx in 0..4u32 {
        let terminated = Arc::new(AtomicBool::new(false));
        terminated_flags.push(terminated.clone());
        behaviors.push(MockBehavior::RunUntilTerminated {
            pid: 6000 + idx,
            healthy: Arc::new(AtomicBool::new(false)),
            terminated,
        });
    }
    let spawner = Arc::new(MockSpawner::new(behaviors));

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        PathBuf::from("/tmp/pen-wedged-backoff-test"),
        PenChannel::Release,
    );
    cfg.initial_backoff = Duration::from_millis(20);
    cfg.max_backoff = Duration::from_millis(60);
    // Deliberately shorter than unhealthy_threshold * health_probe_interval (2 * 15ms = 30ms)
    // to prove an unhealthy wedged child never falsely resets backoff or consecutive_failures.
    cfg.stable_run_threshold = Duration::from_millis(25);
    cfg.max_consecutive_rapid_crashes = 3;
    cfg.health_probe_interval = Duration::from_millis(15);
    cfg.unhealthy_threshold = 2;

    let sup = PenSupervisor::start_with_spawner(cfg, spawner);
    let mut rx = sup.subscribe();

    let expected = [
        (1u64, 1u32, PenHealthState::Backoff, 20u64),
        (2u64, 2u32, PenHealthState::Backoff, 40u64),
        (3u64, 3u32, PenHealthState::Degraded, 60u64),
        (4u64, 4u32, PenHealthState::Degraded, 60u64),
    ];

    for (i, (restarts, failures, expected_state, expected_delay_ms)) in
        expected.into_iter().enumerate()
    {
        let snap = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
            s.restart_count == restarts && s.next_retry_ms.is_some()
        })
        .await;
        assert!(
            terminated_flags[i].load(Ordering::SeqCst),
            "wedged child {i} was not terminated"
        );
        assert_eq!(snap.pid, None);
        assert_eq!(snap.state, expected_state);
        assert_eq!(snap.consecutive_failures, failures);
        assert_eq!(snap.next_retry_ms, Some(expected_delay_ms));
    }

    sup.stop().await;
    assert_eq!(rx.borrow().state, PenHealthState::Stopped);
    assert_eq!(rx.borrow().pid, None);
}

/// Real child wedged-restart test following the fake-child readiness rule:
/// waits up to 10s for the child's ready file before triggering a hung health probe,
/// then verifies the wedged OS child is terminated & reaped and replaced by a new healthy child.
#[cfg(unix)]
#[tokio::test]
async fn supervisor_terminates_reaps_and_restarts_wedged_real_child_process() {
    let dir = tempfile::tempdir().unwrap();
    let ready_file = dir.path().join("child.ready");
    let ready_tmp = dir.path().join("child.ready.tmp");
    let script = format!(
        "trap 'exit 0' TERM INT; echo 'pen fake child started' >&2; printf '%s\\n' \"$$\" > '{}' && mv '{}' '{}'; while true; do sleep 1; done",
        ready_tmp.display(),
        ready_tmp.display(),
        ready_file.display()
    );

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/bin/sh"),
        dir.path().join("pen"),
        PenChannel::Release,
    );
    cfg.extra_args = vec!["-c".into(), script];
    cfg.initial_backoff = Duration::from_millis(50);
    cfg.max_backoff = Duration::from_millis(200);
    cfg.stable_run_threshold = Duration::from_secs(10);
    cfg.health_probe_interval = Duration::from_millis(40);
    cfg.health_probe_timeout = Duration::from_millis(40);
    cfg.unhealthy_threshold = 2;
    cfg.graceful_stop_timeout = Duration::from_secs(2);

    // Start Failing so the supervisor does not attach to a pre-existing external daemon.
    let probe = Arc::new(ToggleProbe::new(ProbeMode::Failing));
    let sup = PenSupervisor::start_with_spawner_and_probe(
        cfg,
        Arc::new(RealProcessSpawner::raw()),
        probe.clone(),
    );
    let mut rx = sup.subscribe();

    // Wait for the first child to spawn, then let health probes pass while waiting for readiness.
    let spawned = wait_for_snapshot(&mut rx, Duration::from_secs(10), |s| s.pid.is_some()).await;
    let old_pid = spawned.pid.expect("initial child pid");
    probe.set(ProbeMode::Healthy);

    // Wait (bounded up to 10s) for child readiness proof before triggering ProbeMode::Hung.
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ready_file.is_file() {
        assert!(
            tokio::time::Instant::now() < ready_deadline,
            "fake child did not write ready file within 10s"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let recorded_pid: u32 = std::fs::read_to_string(&ready_file)
        .expect("read ready file")
        .trim()
        .parse()
        .expect("parse child pid");
    assert_eq!(recorded_pid, old_pid);

    let healthy = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.pid == Some(old_pid)
    })
    .await;
    assert_eq!(healthy.restart_count, 0);

    // Clear readiness marker so we also prove the replacement child boots cleanly.
    std::fs::remove_file(&ready_file).expect("remove first ready file");

    // Wedge the probe -> supervisor must transition to Degraded, terminate & reap old_pid,
    // and spawn a replacement child with a new PID.
    probe.set(ProbeMode::Hung);
    let degraded = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Degraded && s.pid == Some(old_pid)
    })
    .await;
    assert_eq!(degraded.pid, Some(old_pid));

    let replacement = wait_for_snapshot(&mut rx, Duration::from_secs(10), |s| {
        s.pid.is_some() && s.pid != Some(old_pid)
    })
    .await;
    let new_pid = replacement.pid.expect("replacement child pid");
    assert_ne!(new_pid, old_pid);
    assert!(replacement.restart_count >= 1);

    // Allow the replacement child's health probes to succeed.
    probe.set(ProbeMode::Healthy);

    // Verify the wedged OS child was actually terminated and reaped (not left alive or zombie).
    assert_eq!(
        goat2_host_service::host_process::process_gone(old_pid),
        Some(true)
    );
    let exit = replacement
        .last_exit
        .as_ref()
        .expect("wedged termination exit info");
    assert_eq!(exit.code, None);
    assert!(
        exit.reason.contains("wedged"),
        "unexpected exit reason: {}",
        exit.reason
    );
    assert!(
        exit.stderr_tail
            .as_deref()
            .is_some_and(|tail| tail.contains("pen fake child started")),
        "expected stderr tail from terminated wedged child, got {:?}",
        exit.stderr_tail
    );

    // Wait (bounded up to 10s) for replacement child readiness before stopping.
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ready_file.is_file() {
        assert!(
            tokio::time::Instant::now() < ready_deadline,
            "replacement fake child did not write ready file within 10s"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let recovered = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.pid == Some(new_pid)
    })
    .await;
    assert_eq!(recovered.pid, Some(new_pid));
    assert!(recovered.restart_count >= 1);

    // Graceful stop must terminate and reap the replacement child too.
    tokio::time::timeout(Duration::from_secs(5), sup.stop())
        .await
        .expect("supervisor stop completes within deadline");
    assert_eq!(rx.borrow().state, PenHealthState::Stopped);
    assert_eq!(rx.borrow().pid, None);
    assert_eq!(
        goat2_host_service::host_process::process_gone(new_pid),
        Some(true)
    );
}

#[tokio::test]
async fn preexisting_live_daemon_prevents_duplicate_spawn() {
    let terminated = Arc::new(AtomicBool::new(false));
    let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::RunUntilTerminated {
        pid: 8888,
        healthy: Arc::new(AtomicBool::new(true)),
        terminated: terminated.clone(),
    }]));
    // External Pen daemon is already answering on the control socket before supervisor starts.
    let probe = Arc::new(ToggleProbe::new(ProbeMode::Healthy));

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        PathBuf::from("/tmp/pen-external-test"),
        PenChannel::Release,
    );
    cfg.health_probe_interval = Duration::from_millis(15);
    cfg.health_probe_timeout = Duration::from_millis(50);
    cfg.unhealthy_threshold = 2;

    let sup = PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), probe.clone());
    let mut rx = sup.subscribe();

    let attached = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    assert_eq!(attached.pid, None);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);

    // If the external daemon goes down, supervisor spawns its own managed child.
    probe.set(ProbeMode::Failing);
    let spawned = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.pid == Some(8888) && !s.external
    })
    .await;
    assert_eq!(spawned.pid, Some(8888));
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

    sup.stop().await;
    assert!(terminated.load(Ordering::SeqCst));
}

#[cfg(unix)]
#[tokio::test]
async fn child_stderr_tail_is_captured_and_bounded_on_crash() {
    let dir = tempfile::tempdir().unwrap();
    // Emit > 4 KiB of stderr noise followed by a sentinel line, then exit 7.
    let script = "i=0; while [ $i -lt 120 ]; do echo '0123456789abcdef0123456789abcdef0123456789abcdef' >&2; i=$((i+1)); done; echo 'fatal: pen crash sentinel 42' >&2; exit 7";

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/bin/sh"),
        dir.path().join("pen"),
        PenChannel::Release,
    );
    cfg.extra_args = vec!["-c".into(), script.into()];
    cfg.initial_backoff = Duration::from_secs(5);
    cfg.max_backoff = Duration::from_secs(5);
    cfg.health_probe_interval = Duration::from_millis(25);

    let sup = PenSupervisor::start_with_spawner(cfg, Arc::new(RealProcessSpawner::raw()));
    let mut rx = sup.subscribe();

    // Wait bounded up to 10s for the real child to exit and report its stderr tail.
    let crashed =
        wait_for_snapshot(&mut rx, Duration::from_secs(10), |s| s.last_exit.is_some()).await;
    let exit = crashed.last_exit.as_ref().expect("recorded exit info");
    assert_eq!(exit.code, Some(7));
    let tail = exit
        .stderr_tail
        .as_deref()
        .expect("stderr tail captured on crash");
    assert!(
        tail.contains("fatal: pen crash sentinel 42"),
        "unexpected stderr tail: {tail:?}"
    );
    assert!(
        tail.len() <= MAX_STDERR_TAIL_BYTES,
        "stderr tail len {} exceeded cap {}",
        tail.len(),
        MAX_STDERR_TAIL_BYTES
    );

    tokio::time::timeout(Duration::from_secs(5), sup.stop())
        .await
        .expect("supervisor stop completes within deadline");
}

#[tokio::test]
async fn unmarked_exit_zero_restarts_after_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::ExitImmediately(
        PenExitInfo {
            code: Some(0),
            reason: "unexpected clean exit".into(),
            stderr_tail: None,
        },
    )]));
    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        dir.path().join("pen"),
        PenChannel::Release,
    );
    cfg.initial_backoff = Duration::from_millis(200);
    let sup = PenSupervisor::start_with_spawner(cfg, spawner.clone());
    let mut rx = sup.subscribe();
    let backoff =
        wait_for_snapshot(&mut rx, Duration::from_secs(3), |s| s.last_exit.is_some()).await;
    assert_eq!(
        backoff.state,
        PenHealthState::Backoff,
        "unmarked clean exit must restart"
    );
    assert_eq!(backoff.restart_count, 1);
    wait_for_snapshot(&mut rx, Duration::from_secs(3), |s| s.pid == Some(9999)).await;
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 2);
    sup.stop().await;
}

#[tokio::test]
async fn marked_exit_zero_stays_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    let (tx, rx_exit) = oneshot::channel();
    let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::RunUntilExit {
        pid: 5101,
        exit_rx: rx_exit,
        terminated: Arc::new(AtomicBool::new(false)),
    }]));
    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        pen_home.clone(),
        PenChannel::Release,
    );
    cfg.health_probe_interval = Duration::from_millis(20);
    let sup = PenSupervisor::start_with_spawner(cfg, spawner.clone());
    let mut rx = sup.subscribe();
    wait_for_snapshot(&mut rx, Duration::from_secs(3), |s| s.pid == Some(5101)).await;
    std::fs::write(pen_home.join("down"), "manual\n").unwrap();
    tx.send(PenExitInfo {
        code: Some(0),
        reason: "stopped".into(),
        stderr_tail: None,
    })
    .unwrap();
    wait_for_snapshot(&mut rx, Duration::from_secs(3), |s| {
        s.state == PenHealthState::Stopped && s.last_exit.is_some()
    })
    .await;
    assert!(
        tokio::time::timeout(Duration::from_millis(120), rx.changed())
            .await
            .is_err()
    );
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);
    sup.stop().await;
}
#[tokio::test]
async fn down_and_left_markers_prevent_spawn_and_resume_when_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    std::fs::write(pen_home.join("down"), "manual\n").unwrap();

    let (exit_tx, exit_rx) = oneshot::channel();
    let terminated = Arc::new(AtomicBool::new(false));
    let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::RunUntilExit {
        pid: 5101,
        exit_rx,
        terminated,
    }]));

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        pen_home.clone(),
        PenChannel::Release,
    );
    cfg.initial_backoff = Duration::from_millis(15);
    cfg.max_backoff = Duration::from_millis(60);
    cfg.health_probe_interval = Duration::from_millis(15);

    let sup = PenSupervisor::start_with_spawner(cfg, spawner.clone());
    let mut rx = sup.subscribe();

    // `down` marker present at startup -> starts into Stopped with 0 spawns.
    let stopped = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Stopped
    })
    .await;
    assert_eq!(stopped.pid, None);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(sup.snapshot().state, PenHealthState::Stopped);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);

    // Removing `down` resumes supervision and spawns the managed child.
    std::fs::remove_file(pen_home.join("down")).unwrap();
    let healthy = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.pid == Some(5101)
    })
    .await;
    assert_eq!(healthy.restart_count, 0);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

    // Writing `left` before the child crashes/exits stops immediately with zero crash-loop respawns.
    std::fs::write(pen_home.join("left"), "left mesh\n").unwrap();
    exit_tx
        .send(PenExitInfo {
            code: Some(1),
            reason: "exited after leaving mesh".into(),
            stderr_tail: None,
        })
        .expect("send child exit");

    let left_stopped = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Stopped && s.last_exit.is_some()
    })
    .await;
    assert_eq!(left_stopped.pid, None);
    assert_eq!(left_stopped.restart_count, 0);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(sup.snapshot().state, PenHealthState::Stopped);
    assert_eq!(sup.snapshot().restart_count, 0);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

    sup.stop().await;
    assert_eq!(rx.borrow().state, PenHealthState::Stopped);
}

#[tokio::test]
async fn external_service_managed_does_not_spawn_unmanaged_child_after_external_stop() {
    let dir = tempfile::tempdir().unwrap();
    let spawner = Arc::new(MockSpawner::new(vec![]));
    let probe = Arc::new(ToggleProbe::new(ProbeMode::Healthy));

    let mut cfg = SupervisorConfig::new(
        PathBuf::from("/nonexistent/goat2-pen"),
        dir.path().join("pen"),
        PenChannel::Release,
    );
    cfg.external_service_managed = true;
    cfg.health_probe_interval = Duration::from_millis(15);
    cfg.health_probe_timeout = Duration::from_millis(40);
    cfg.unhealthy_threshold = 2;

    let sup = PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), probe.clone());
    let mut rx = sup.subscribe();

    // Attaches to the externally managed daemon without spawning a child.
    let attached = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    assert_eq!(attached.pid, None);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);

    // External daemon stops (e.g. launchctl/systemctl stop) -> transitions to Stopped with 0 spawns.
    probe.set(ProbeMode::Failing);
    let stopped = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Stopped && !s.external
    })
    .await;
    assert_eq!(stopped.pid, None);
    assert_eq!(stopped.restart_count, 0);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(sup.snapshot().state, PenHealthState::Stopped);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);

    // External daemon comes back -> re-attaches without ever spawning an unmanaged child.
    probe.set(ProbeMode::Healthy);
    let reattached = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    assert_eq!(reattached.pid, None);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);

    sup.stop().await;
    assert_eq!(rx.borrow().state, PenHealthState::Stopped);
}

/// A Rust daemon no service runs, of some version, that yields when it is asked to.
struct VersionedProbe {
    alive: AtomicBool,
    yields: AtomicUsize,
    version: &'static str,
    /// A person's goat2-pen down that lands while the node yields: it writes this folder's down marker.
    person_downs: Option<PathBuf>,
}
impl HealthProbe for VersionedProbe {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { self.status().await.map(|_| ()) })
    }
    fn status(&self) -> BoxFuture<'_, Result<ExternalPenStatus, String>> {
        let answer = if self.alive.load(Ordering::SeqCst) {
            Ok(ExternalPenStatus {
                version: Some(self.version.into()),
                pid: Some(77),
                features: None,
            })
        } else {
            Err("stopped".into())
        };
        Box::pin(async move { answer })
    }
    fn yield_rust(&self) -> BoxFuture<'_, Result<(), String>> {
        self.yields.fetch_add(1, Ordering::SeqCst);
        self.alive.store(false, Ordering::SeqCst);
        if let Some(home) = &self.person_downs {
            std::fs::write(home.join("down"), "").unwrap();
        }
        Box::pin(async { Ok(()) })
    }
}

const BUNDLED: &str = "pen 0.1.0-nightly.20261205.6";

fn versioned(version: &'static str, person_downs: Option<PathBuf>) -> Arc<VersionedProbe> {
    Arc::new(VersionedProbe {
        alive: AtomicBool::new(true),
        yields: AtomicUsize::new(0),
        version,
        person_downs,
    })
}

/// A supervisor of `home` whose goat2-pen-rust is there and has the version [BUNDLED].
fn supervise(
    home: &Path,
    spawner: &Arc<MockSpawner>,
    probe: &Arc<VersionedProbe>,
) -> PenSupervisor {
    // any executable file: the mock spawner starts nothing
    let program = std::env::current_exe().unwrap();
    let mut cfg = SupervisorConfig::new(program, home.into(), PenChannel::Release);
    cfg.bundled_version = Some(BUNDLED.into());
    cfg.health_probe_interval = Duration::from_millis(20);
    PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), probe.clone())
}

#[tokio::test]
async fn an_older_daemon_is_replaced_and_one_in_step_is_used() {
    for (version, replace) in [(BUNDLED, false), ("pen 0.1.0-nightly.20261205.3", true)] {
        let dir = tempfile::tempdir().unwrap();
        let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::RunUntilTerminated {
            pid: 88,
            healthy: Arc::new(AtomicBool::new(true)),
            terminated: Arc::new(AtomicBool::new(false)),
        }]));
        let probe = versioned(version, None);
        let sup = supervise(dir.path(), &spawner, &probe);
        wait_for_snapshot(&mut sup.subscribe(), Duration::from_secs(3), |s| {
            if replace {
                s.pid.is_some() && !s.external
            } else {
                s.external && s.state == PenHealthState::Healthy
            }
        })
        .await;
        assert_eq!(probe.yields.load(Ordering::SeqCst), usize::from(replace));
        assert_eq!(spawner.spawns.load(Ordering::SeqCst), usize::from(replace));
        sup.stop().await;
    }
}

// A person's goat2-pen down that lands while the node yields wins: its down marker stays and nothing starts.
#[tokio::test]
async fn a_persons_down_during_the_replacement_keeps_pen_down() {
    let dir = tempfile::tempdir().unwrap();
    let spawner = Arc::new(MockSpawner::new(vec![]));
    let probe = versioned("pen 0.1.0-nightly.20261201.1", Some(dir.path().into()));
    let sup = supervise(dir.path(), &spawner, &probe);
    wait_for_snapshot(&mut sup.subscribe(), Duration::from_secs(3), |s| {
        s.state == PenHealthState::Stopped
    })
    .await;
    assert_eq!(probe.yields.load(Ordering::SeqCst), 1);
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);
    assert!(dir.path().join("down").exists());
    sup.stop().await;
}

/// A child that keeps failing is retried with backoff, and diagnostics say how it fails.
#[tokio::test]
async fn a_child_that_keeps_failing_is_reported_and_retried() {
    let dir = tempfile::tempdir().unwrap();
    let crash = || {
        MockBehavior::ExitImmediately(PenExitInfo {
            code: Some(7),
            reason: "exit status: 7".into(),
            stderr_tail: None,
        })
    };
    let spawner = Arc::new(MockSpawner::new((0..4).map(|_| crash()).collect()));
    let mut cfg = SupervisorConfig::new(
        "/x/goat2-pen-rust".into(),
        dir.path().into(),
        PenChannel::Release,
    );
    cfg.initial_backoff = Duration::from_millis(5);
    cfg.max_backoff = Duration::from_millis(5);
    let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = reports.clone();
    cfg.report = Some(crate::pen_node::Report(Arc::new(move |p| {
        sink.lock().unwrap().push(p)
    })));
    let sup = PenSupervisor::start_with_spawner(cfg, spawner.clone());
    wait_for_snapshot(&mut sup.subscribe(), Duration::from_secs(3), |s| {
        s.pid == Some(9999)
    })
    .await;
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 5);
    let said: Vec<String> = reports.lock().unwrap().iter().flatten().cloned().collect();
    assert_eq!(
        said,
        [
            "goat2-pen-rust failed 3 times in a row (last: exit status: 7)",
            "goat2-pen-rust failed 4 times in a row (last: exit status: 7)",
        ]
    );
    sup.stop().await;
}

#[tokio::test]
async fn dropping_supervisor_without_stop_aborts_task_and_stops_child() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = SupervisorConfig::new(
        "/x/goat2-pen-rust".into(),
        dir.path().into(),
        PenChannel::Release,
    );
    assert!(
        cfg.graceful_stop_timeout <= Duration::from_millis(4000),
        "graceful_stop_timeout ({:?}) must leave headroom inside 5.5s host PEN_STOP_BUDGET",
        cfg.graceful_stop_timeout
    );
    let dropped = Arc::new(tokio::sync::Notify::new());
    struct DropNotifyProcess {
        dropped: Arc<tokio::sync::Notify>,
    }
    impl Drop for DropNotifyProcess {
        fn drop(&mut self) {
            self.dropped.notify_one();
        }
    }
    impl PenProcess for DropNotifyProcess {
        fn pid(&self) -> Option<u32> {
            Some(4242)
        }
        fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>> {
            Box::pin(std::future::pending())
        }
        fn probe_health(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(async { true })
        }
        fn terminate(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            // Simulate a hung terminate that exceeds shutdown budget; Drop must abort the task.
            Box::pin(std::future::pending())
        }
    }
    struct OneSpawner(Arc<tokio::sync::Notify>);
    impl ProcessSpawner for OneSpawner {
        fn spawn(&self, _: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
            Ok(Box::new(DropNotifyProcess {
                dropped: self.0.clone(),
            }))
        }
    }
    let sup = PenSupervisor::start_with_spawner(cfg.clone(), Arc::new(OneSpawner(dropped.clone())));
    wait_for_snapshot(&mut sup.subscribe(), Duration::from_secs(2), |s| {
        s.pid == Some(4242)
    })
    .await;
    let notified = dropped.notified();
    drop(sup);
    tokio::time::timeout(Duration::from_secs(1), notified)
        .await
        .expect("dropping PenSupervisor without stop() must abort supervisor task and drop child");

    // Cancelling/timing out `stop().await` mid-shutdown must also abort the task and drop child.
    let dropped_on_timeout = Arc::new(tokio::sync::Notify::new());
    let sup2 =
        PenSupervisor::start_with_spawner(cfg, Arc::new(OneSpawner(dropped_on_timeout.clone())));
    wait_for_snapshot(&mut sup2.subscribe(), Duration::from_secs(2), |s| {
        s.pid == Some(4242)
    })
    .await;
    let notified2 = dropped_on_timeout.notified();
    assert!(
        tokio::time::timeout(Duration::from_millis(20), sup2.stop())
            .await
            .is_err(),
        "hung terminate should hit timeout"
    );
    tokio::time::timeout(Duration::from_secs(1), notified2)
        .await
        .expect("cancelling stop().await must still abort supervisor task and drop child");
}
