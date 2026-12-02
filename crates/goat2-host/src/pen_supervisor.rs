//! Host-managed supervision for the local `goat2-pen` daemon process.
//!
//! Supervises a child `goat2-pen` process with bounded exponential backoff, stable-run backoff
//! reset, periodic health probing, structured health snapshots over `tokio::sync::watch`, and
//! graceful stop with guaranteed child reaping.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_mesh::pen::PenChannel;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// Configuration for a host-managed `goat2-pen` supervisor.
#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    /// Path to the `goat2-pen` (or channel-appropriate) executable.
    pub binary: PathBuf,
    /// State home directory for the Pen node (`<data_dir>/pen`).
    pub pen_home: PathBuf,
    /// Release or Dev channel (determines the home environment variable).
    pub channel: PenChannel,
    /// Additional arguments appended to the spawned command.
    pub extra_args: Vec<String>,
    /// Initial restart delay after a crash or spawn failure.
    pub initial_backoff: Duration,
    /// Maximum restart delay after repeated rapid crashes.
    pub max_backoff: Duration,
    /// Minimum uptime required to consider a run stable and reset backoff.
    pub stable_run_threshold: Duration,
    /// Number of consecutive rapid failures before reporting [`PenHealthState::Degraded`].
    pub max_consecutive_rapid_crashes: u32,
    /// Interval between liveness/health probes while the child is running.
    pub health_probe_interval: Duration,
    /// Maximum time to wait for graceful termination before force-killing the child.
    pub graceful_stop_timeout: Duration,
}

impl SupervisorConfig {
    /// Creates a supervisor configuration with conservative production defaults.
    pub fn new(binary: PathBuf, pen_home: PathBuf, channel: PenChannel) -> Self {
        Self {
            binary,
            pen_home,
            channel,
            extra_args: Vec::new(),
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
            stable_run_threshold: Duration::from_secs(60),
            max_consecutive_rapid_crashes: 5,
            health_probe_interval: Duration::from_secs(5),
            graceful_stop_timeout: Duration::from_secs(5),
        }
    }

    /// Derives the supervisor configuration for a host data directory (matching `pen_service`).
    pub fn for_data_dir(data_dir: &Path, binary: PathBuf) -> Self {
        let channel = crate::pen_service::pen_channel(data_dir);
        let pen_home = data_dir.join("pen");
        Self::new(binary, pen_home, channel)
    }
}

/// Bounded exponential backoff policy that resets after a stable run.
#[derive(Debug, Clone)]
pub struct BackoffPolicy {
    initial: Duration,
    max: Duration,
    stable_run_threshold: Duration,
    current: Duration,
}

impl BackoffPolicy {
    pub fn new(initial: Duration, max: Duration, stable_run_threshold: Duration) -> Self {
        let safe_initial = initial.max(Duration::from_millis(1));
        let safe_max = max.max(safe_initial);
        Self {
            initial: safe_initial,
            max: safe_max,
            stable_run_threshold,
            current: Duration::ZERO,
        }
    }

    /// Computes the next retry delay given how long the previous run lasted.
    pub fn next_delay(&mut self, run_duration: Duration) -> Duration {
        if run_duration >= self.stable_run_threshold {
            self.current = self.initial;
            return self.current;
        }
        if self.current.is_zero() {
            self.current = self.initial;
        } else {
            self.current = self.current.saturating_mul(2).clamp(self.initial, self.max);
        }
        self.current
    }

    /// Resets the backoff state so the next failure starts at `initial`.
    pub fn reset(&mut self) {
        self.current = Duration::ZERO;
    }
}

/// Lifecycle and health state of the supervised Pen process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PenHealthState {
    Stopped,
    Starting,
    Healthy,
    Degraded,
    Backoff,
}

/// Details of the most recent process exit or spawn failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PenExitInfo {
    pub code: Option<i32>,
    pub reason: String,
}

/// Published snapshot of supervisor health and restart telemetry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PenHealthSnapshot {
    pub state: PenHealthState,
    pub pid: Option<u32>,
    pub restart_count: u64,
    pub consecutive_failures: u32,
    pub last_exit: Option<PenExitInfo>,
    pub next_retry_ms: Option<u64>,
    pub uptime_ms: Option<u64>,
}

impl Default for PenHealthSnapshot {
    fn default() -> Self {
        Self {
            state: PenHealthState::Stopped,
            pid: None,
            restart_count: 0,
            consecutive_failures: 0,
            last_exit: None,
            next_retry_ms: None,
            uptime_ms: None,
        }
    }
}

/// Abstraction over a running supervised Pen child process.
pub trait PenProcess: Send {
    fn pid(&self) -> Option<u32>;
    fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>>;
    fn probe_health(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;
    fn terminate(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Factory for spawning supervised Pen child processes (real OS child or deterministic mock).
pub trait ProcessSpawner: Send + Sync {
    fn spawn(&self, config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String>;
}

/// Spawns a real child process via `tokio::process::Command`.
#[derive(Debug, Clone)]
pub struct RealProcessSpawner {
    pen_subcommand: bool,
}

impl RealProcessSpawner {
    /// Production spawner invoking `<binary> up --foreground --no-service <extra_args...>`.
    pub fn pen() -> Self {
        Self {
            pen_subcommand: true,
        }
    }

    /// Raw spawner invoking `<binary> <extra_args...>` directly (useful for testing with a fake child).
    pub fn raw() -> Self {
        Self {
            pen_subcommand: false,
        }
    }
}

impl Default for RealProcessSpawner {
    fn default() -> Self {
        Self::pen()
    }
}

impl ProcessSpawner for RealProcessSpawner {
    fn spawn(&self, config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
        let mut cmd = tokio::process::Command::new(&config.binary);
        if self.pen_subcommand {
            cmd.args(["up", "--foreground", "--no-service"]);
        }
        cmd.args(&config.extra_args)
            .env(config.channel.home_env(), &config.pen_home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let child = cmd
            .spawn()
            .map_err(|err| format!("failed to spawn {}: {err}", config.binary.display()))?;
        Ok(Box::new(RealPenProcess {
            child,
            graceful_stop_timeout: config.graceful_stop_timeout,
        }))
    }
}

struct RealPenProcess {
    child: tokio::process::Child,
    graceful_stop_timeout: Duration,
}

impl PenProcess for RealPenProcess {
    fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>> {
        Box::pin(async move {
            match self.child.wait().await {
                Ok(status) => {
                    let code = status.code();
                    let reason = if status.success() {
                        "exited cleanly".to_owned()
                    } else if let Some(c) = code {
                        format!("exited with code {c}")
                    } else {
                        "terminated by signal".to_owned()
                    };
                    PenExitInfo { code, reason }
                }
                Err(err) => PenExitInfo {
                    code: None,
                    reason: format!("wait error: {err}"),
                },
            }
        })
    }

    fn probe_health(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async move { matches!(self.child.try_wait(), Ok(None)) })
    }

    fn terminate(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            #[cfg(unix)]
            if let Some(pid) = self.child.id()
                && pid > 0
                && pid <= i32::MAX as u32
            {
                // SAFETY: sending SIGTERM to the child PID owned by this process.
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
                if tokio::time::timeout(self.graceful_stop_timeout, self.child.wait())
                    .await
                    .is_ok()
                {
                    return;
                }
            }
            let _ = self.child.start_kill();
            let _ = self.child.wait().await;
        })
    }
}

/// Handle to a running host-managed `goat2-pen` supervisor loop.
pub struct PenSupervisor {
    shutdown_tx: watch::Sender<bool>,
    health_rx: watch::Receiver<PenHealthSnapshot>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl PenSupervisor {
    /// Starts supervising `goat2-pen` using [`RealProcessSpawner::pen`].
    pub fn start(config: SupervisorConfig) -> Self {
        Self::start_with_spawner(config, Arc::new(RealProcessSpawner::pen()))
    }

    /// Starts supervising with an injected [`ProcessSpawner`] (production or mock).
    pub fn start_with_spawner(config: SupervisorConfig, spawner: Arc<dyn ProcessSpawner>) -> Self {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let initial = PenHealthSnapshot {
            state: PenHealthState::Starting,
            ..PenHealthSnapshot::default()
        };
        let (health_tx, health_rx) = watch::channel(initial);
        let task = tokio::spawn(run_supervisor_loop(config, spawner, shutdown_rx, health_tx));
        Self {
            shutdown_tx,
            health_rx,
            task: Some(task),
        }
    }

    /// Subscribes to live [`PenHealthSnapshot`] updates.
    pub fn subscribe(&self) -> watch::Receiver<PenHealthSnapshot> {
        self.health_rx.clone()
    }

    /// Returns the latest health snapshot.
    pub fn snapshot(&self) -> PenHealthSnapshot {
        self.health_rx.borrow().clone()
    }

    /// Requests graceful shutdown and waits until the child is terminated and reaped.
    pub async fn stop(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for PenSupervisor {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
    }
}

async fn run_supervisor_loop(
    config: SupervisorConfig,
    spawner: Arc<dyn ProcessSpawner>,
    mut shutdown_rx: watch::Receiver<bool>,
    health_tx: watch::Sender<PenHealthSnapshot>,
) {
    let mut backoff = BackoffPolicy::new(
        config.initial_backoff,
        config.max_backoff,
        config.stable_run_threshold,
    );
    let mut restart_count: u64 = 0;
    let mut consecutive_failures: u32 = 0;
    let mut last_exit: Option<PenExitInfo> = None;

    let publish = |snapshot: PenHealthSnapshot| {
        let _ = health_tx.send(snapshot);
    };

    loop {
        if *shutdown_rx.borrow() {
            publish(PenHealthSnapshot {
                state: PenHealthState::Stopped,
                pid: None,
                restart_count,
                consecutive_failures,
                last_exit,
                next_retry_ms: None,
                uptime_ms: None,
            });
            return;
        }

        publish(PenHealthSnapshot {
            state: PenHealthState::Starting,
            pid: None,
            restart_count,
            consecutive_failures,
            last_exit: last_exit.clone(),
            next_retry_ms: None,
            uptime_ms: None,
        });

        let mut child = match spawner.spawn(&config) {
            Ok(child) => child,
            Err(err) => {
                consecutive_failures = consecutive_failures.saturating_add(1);
                restart_count = restart_count.saturating_add(1);
                let delay = backoff.next_delay(Duration::ZERO);
                last_exit = Some(PenExitInfo {
                    code: None,
                    reason: err,
                });
                let state = if consecutive_failures >= config.max_consecutive_rapid_crashes {
                    PenHealthState::Degraded
                } else {
                    PenHealthState::Backoff
                };
                publish(PenHealthSnapshot {
                    state,
                    pid: None,
                    restart_count,
                    consecutive_failures,
                    last_exit: last_exit.clone(),
                    next_retry_ms: Some(delay.as_millis() as u64),
                    uptime_ms: None,
                });
                if wait_backoff_or_shutdown(delay, &mut shutdown_rx).await {
                    publish(PenHealthSnapshot {
                        state: PenHealthState::Stopped,
                        pid: None,
                        restart_count,
                        consecutive_failures,
                        last_exit,
                        next_retry_ms: None,
                        uptime_ms: None,
                    });
                    return;
                }
                continue;
            }
        };

        let started_at = Instant::now();
        let pid = child.pid();
        let initial_healthy = child.probe_health().await;
        publish(PenHealthSnapshot {
            state: if initial_healthy {
                PenHealthState::Healthy
            } else {
                PenHealthState::Starting
            },
            pid,
            restart_count,
            consecutive_failures,
            last_exit: last_exit.clone(),
            next_retry_ms: None,
            uptime_ms: Some(started_at.elapsed().as_millis() as u64),
        });

        let probe_interval = config.health_probe_interval.max(Duration::from_millis(10));
        let mut probe_timer = tokio::time::interval(probe_interval);
        probe_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume immediate first tick; we already probed on start.
        probe_timer.tick().await;

        let exit_info = loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        child.terminate().await;
                        publish(PenHealthSnapshot {
                            state: PenHealthState::Stopped,
                            pid: None,
                            restart_count,
                            consecutive_failures,
                            last_exit,
                            next_retry_ms: None,
                            uptime_ms: None,
                        });
                        return;
                    }
                }
                exit = child.wait() => {
                    break exit;
                }
                _ = probe_timer.tick() => {
                    let alive = child.probe_health().await;
                    let ran = started_at.elapsed();
                    if alive && ran >= config.stable_run_threshold {
                        consecutive_failures = 0;
                        backoff.reset();
                    }
                    let state = if alive {
                        PenHealthState::Healthy
                    } else {
                        PenHealthState::Degraded
                    };
                    publish(PenHealthSnapshot {
                        state,
                        pid,
                        restart_count,
                        consecutive_failures,
                        last_exit: last_exit.clone(),
                        next_retry_ms: None,
                        uptime_ms: Some(ran.as_millis() as u64),
                    });
                }
            }
        };

        let ran = started_at.elapsed();
        if ran >= config.stable_run_threshold {
            consecutive_failures = 0;
        } else {
            consecutive_failures = consecutive_failures.saturating_add(1);
        }
        restart_count = restart_count.saturating_add(1);
        last_exit = Some(exit_info);
        let delay = backoff.next_delay(ran);
        let state = if consecutive_failures >= config.max_consecutive_rapid_crashes {
            PenHealthState::Degraded
        } else {
            PenHealthState::Backoff
        };

        publish(PenHealthSnapshot {
            state,
            pid: None,
            restart_count,
            consecutive_failures,
            last_exit: last_exit.clone(),
            next_retry_ms: Some(delay.as_millis() as u64),
            uptime_ms: None,
        });

        if wait_backoff_or_shutdown(delay, &mut shutdown_rx).await {
            publish(PenHealthSnapshot {
                state: PenHealthState::Stopped,
                pid: None,
                restart_count,
                consecutive_failures,
                last_exit,
                next_retry_ms: None,
                uptime_ms: None,
            });
            return;
        }
    }
}

async fn wait_backoff_or_shutdown(
    delay: Duration,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> bool {
    if *shutdown_rx.borrow() {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(delay) => *shutdown_rx.borrow(),
        _ = shutdown_rx.changed() => *shutdown_rx.borrow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::oneshot;

    #[test]
    fn backoff_policy_doubles_caps_and_resets_after_stable_run() {
        let ms = Duration::from_millis;
        let mut policy = BackoffPolicy::new(ms(100), ms(600), Duration::from_secs(10));

        assert_eq!(policy.next_delay(ms(50)), ms(100));
        assert_eq!(policy.next_delay(ms(50)), ms(200));
        assert_eq!(policy.next_delay(ms(50)), ms(400));
        assert_eq!(policy.next_delay(ms(50)), ms(600));
        assert_eq!(policy.next_delay(ms(50)), ms(600));

        // Stable run resets backoff back to initial.
        assert_eq!(policy.next_delay(Duration::from_secs(10)), ms(100));
        assert_eq!(policy.next_delay(ms(10)), ms(200));
    }

    enum MockBehavior {
        SpawnError(String),
        ExitImmediately(PenExitInfo),
        RunUntilTerminated {
            pid: u32,
            healthy: Arc<AtomicBool>,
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
                if let Some(rx) = self.exit_rx.take() {
                    rx.await.unwrap_or(PenExitInfo {
                        code: None,
                        reason: "channel closed".into(),
                    })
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
                });
            }
            Box::pin(async {})
        }
    }

    struct MockSpawner {
        script: Mutex<VecDeque<MockBehavior>>,
        spawns: AtomicUsize,
    }

    impl MockSpawner {
        fn new(behaviors: Vec<MockBehavior>) -> Self {
            Self {
                script: Mutex::new(behaviors.into()),
                spawns: AtomicUsize::new(0),
            }
        }
    }

    impl ProcessSpawner for MockSpawner {
        fn spawn(&self, _config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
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
    async fn supervisor_restarts_with_backoff_degrades_and_recovers_on_healthy_process() {
        let healthy = Arc::new(AtomicBool::new(true));
        let terminated = Arc::new(AtomicBool::new(false));
        let spawner = Arc::new(MockSpawner::new(vec![
            MockBehavior::SpawnError("missing binary".into()),
            MockBehavior::ExitImmediately(PenExitInfo {
                code: Some(1),
                reason: "crash 1".into(),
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

        // Flip health probe false -> transitions to Degraded.
        healthy.store(false, Ordering::SeqCst);
        let degraded = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
            s.state == PenHealthState::Degraded && s.pid == Some(4242)
        })
        .await;
        assert_eq!(degraded.state, PenHealthState::Degraded);

        // Graceful stop terminates and reaps the mock process.
        sup.stop().await;
        assert!(terminated.load(Ordering::SeqCst));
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
        assert_eq!(crate::server::process_gone(child_pid), Some(true));
    }
}
