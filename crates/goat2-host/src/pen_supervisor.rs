//! Host-managed supervision for the local `goat2-pen` daemon process.
//!
//! Supervises a child `goat2-pen` process with bounded exponential backoff, stable-run backoff
//! reset, periodic health probing, structured health snapshots over `tokio::sync::watch`, and
//! graceful stop with guaranteed child reaping.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_mesh::pen::{PenChannel, PenNode};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// Maximum bytes retained from a supervised child's stderr tail.
pub const MAX_STDERR_TAIL_BYTES: usize = 4096;

/// Boxed future alias used by [`HealthProbe`].
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Probes whether the local Pen daemon is responsive (for example via its control socket).
pub trait HealthProbe: Send + Sync {
    fn check(&self) -> BoxFuture<'_, Result<(), String>>;
}

/// Default [`HealthProbe`] that connects to the local Pen node's control socket.
#[derive(Debug, Clone)]
pub struct ControlSocketProbe {
    node: PenNode,
    timeout: Duration,
}

impl ControlSocketProbe {
    pub fn new(node: PenNode, timeout: Duration) -> Self {
        Self { node, timeout }
    }

    pub fn from_config(config: &SupervisorConfig) -> Self {
        Self {
            node: PenNode {
                dir: config.pen_home.clone(),
                channel: config.channel,
            },
            timeout: config.health_probe_timeout,
        }
    }
}

impl HealthProbe for ControlSocketProbe {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            match tokio::time::timeout(self.timeout, goat2_mesh::pen::connect(&self.node)).await {
                Ok(Ok(_stream)) => Ok(()),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("control socket probe timed out".to_owned()),
            }
        })
    }
}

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
    /// Maximum duration allowed for a single [`HealthProbe::check`] call.
    pub health_probe_timeout: Duration,
    /// Number of consecutive failed health probes before transitioning to [`PenHealthState::Degraded`].
    pub unhealthy_threshold: u32,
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
            health_probe_timeout: Duration::from_secs(2),
            unhealthy_threshold: 2,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
}

/// Published snapshot of supervisor health and restart telemetry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PenHealthSnapshot {
    pub state: PenHealthState,
    pub pid: Option<u32>,
    #[serde(default)]
    pub external: bool,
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
            external: false,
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
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|err| format!("failed to spawn {}: {err}", config.binary.display()))?;
        let stderr_task = spawn_stderr_drain(child.stderr.take());
        Ok(Box::new(RealPenProcess {
            child,
            graceful_stop_timeout: config.graceful_stop_timeout,
            stderr_task,
        }))
    }
}

fn spawn_stderr_drain(
    stderr: Option<tokio::process::ChildStderr>,
) -> Option<tokio::task::JoinHandle<String>> {
    let mut stderr = stderr?;
    Some(tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        let mut tail = VecDeque::with_capacity(MAX_STDERR_TAIL_BYTES);
        let mut chunk = [0u8; 1024];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    for &b in &chunk[..n] {
                        if tail.len() == MAX_STDERR_TAIL_BYTES {
                            tail.pop_front();
                        }
                        tail.push_back(b);
                    }
                }
            }
        }
        let bytes: Vec<u8> = tail.into_iter().collect();
        String::from_utf8_lossy(&bytes).trim().to_owned()
    }))
}

struct RealPenProcess {
    child: tokio::process::Child,
    graceful_stop_timeout: Duration,
    stderr_task: Option<tokio::task::JoinHandle<String>>,
}

impl RealPenProcess {
    async fn take_stderr_tail(&mut self) -> Option<String> {
        let mut handle = self.stderr_task.take()?;
        match tokio::time::timeout(Duration::from_millis(500), &mut handle).await {
            Ok(Ok(s)) if !s.is_empty() => Some(s),
            Ok(_) => None,
            Err(_) => {
                handle.abort();
                None
            }
        }
    }
}

impl PenProcess for RealPenProcess {
    fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>> {
        Box::pin(async move {
            match self.child.wait().await {
                Ok(status) => {
                    let stderr_tail = self.take_stderr_tail().await;
                    let code = status.code();
                    let reason = if status.success() {
                        "exited cleanly".to_owned()
                    } else if let Some(c) = code {
                        format!("exited with code {c}")
                    } else {
                        "terminated by signal".to_owned()
                    };
                    PenExitInfo {
                        code,
                        reason,
                        stderr_tail,
                    }
                }
                Err(err) => {
                    let stderr_tail = self.take_stderr_tail().await;
                    PenExitInfo {
                        code: None,
                        reason: format!("wait error: {err}"),
                        stderr_tail,
                    }
                }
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
                    if let Some(handle) = self.stderr_task.take() {
                        handle.abort();
                    }
                    return;
                }
            }
            let _ = self.child.start_kill();
            let _ = self.child.wait().await;
            if let Some(handle) = self.stderr_task.take() {
                handle.abort();
            }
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
    /// Starts supervising `goat2-pen` using [`RealProcessSpawner::pen`] and [`ControlSocketProbe`].
    pub fn start(config: SupervisorConfig) -> Self {
        let probe = Arc::new(ControlSocketProbe::from_config(&config));
        Self::start_internal(config, Arc::new(RealProcessSpawner::pen()), Some(probe))
    }

    /// Starts supervising with an injected [`ProcessSpawner`] (production or mock) and process-only
    /// liveness checks.
    pub fn start_with_spawner(config: SupervisorConfig, spawner: Arc<dyn ProcessSpawner>) -> Self {
        Self::start_internal(config, spawner, None)
    }

    /// Starts supervising with an injected [`ProcessSpawner`] and [`HealthProbe`].
    pub fn start_with_spawner_and_probe(
        config: SupervisorConfig,
        spawner: Arc<dyn ProcessSpawner>,
        probe: Arc<dyn HealthProbe>,
    ) -> Self {
        Self::start_internal(config, spawner, Some(probe))
    }

    fn start_internal(
        config: SupervisorConfig,
        spawner: Arc<dyn ProcessSpawner>,
        probe: Option<Arc<dyn HealthProbe>>,
    ) -> Self {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let initial = PenHealthSnapshot {
            state: PenHealthState::Starting,
            ..PenHealthSnapshot::default()
        };
        let (health_tx, health_rx) = watch::channel(initial);
        let task = tokio::spawn(run_supervisor_loop(
            config,
            spawner,
            probe,
            shutdown_rx,
            health_tx,
        ));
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

async fn run_probe(probe: &dyn HealthProbe, timeout: Duration) -> Result<(), String> {
    match tokio::time::timeout(timeout.max(Duration::from_millis(5)), probe.check()).await {
        Ok(res) => res,
        Err(_) => Err("health probe timed out".to_owned()),
    }
}

async fn run_supervisor_loop(
    config: SupervisorConfig,
    spawner: Arc<dyn ProcessSpawner>,
    probe: Option<Arc<dyn HealthProbe>>,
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
    let unhealthy_threshold = config.unhealthy_threshold.max(1);
    let probe_interval = config.health_probe_interval.max(Duration::from_millis(10));

    let publish = |snapshot: PenHealthSnapshot| {
        let _ = health_tx.send(snapshot);
    };

    loop {
        if *shutdown_rx.borrow() {
            publish(PenHealthSnapshot {
                state: PenHealthState::Stopped,
                pid: None,
                external: false,
                restart_count,
                consecutive_failures,
                last_exit,
                next_retry_ms: None,
                uptime_ms: None,
            });
            return;
        }

        // Before spawning a child process, check whether an external Pen daemon is already alive
        // on the control socket so we attach to it instead of spawning a duplicate daemon.
        if let Some(ref health_probe) = probe {
            let external_alive = tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        publish(PenHealthSnapshot {
                            state: PenHealthState::Stopped,
                            pid: None,
                            external: false,
                            restart_count,
                            consecutive_failures,
                            last_exit,
                            next_retry_ms: None,
                            uptime_ms: None,
                        });
                        return;
                    }
                    false
                }
                res = run_probe(health_probe.as_ref(), config.health_probe_timeout) => res.is_ok(),
            };
            if external_alive {
                let attached_at = Instant::now();
                consecutive_failures = 0;
                backoff.reset();
                publish(PenHealthSnapshot {
                    state: PenHealthState::Healthy,
                    pid: None,
                    external: true,
                    restart_count,
                    consecutive_failures,
                    last_exit: last_exit.clone(),
                    next_retry_ms: None,
                    uptime_ms: Some(0),
                });

                let mut ext_timer = tokio::time::interval(probe_interval);
                ext_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                ext_timer.tick().await;
                let mut ext_probe_failures: u32 = 0;

                loop {
                    tokio::select! {
                        _ = shutdown_rx.changed() => {
                            if *shutdown_rx.borrow() {
                                publish(PenHealthSnapshot {
                                    state: PenHealthState::Stopped,
                                    pid: None,
                                    external: false,
                                    restart_count,
                                    consecutive_failures,
                                    last_exit,
                                    next_retry_ms: None,
                                    uptime_ms: None,
                                });
                                return;
                            }
                        }
                        _ = ext_timer.tick() => {
                            let ok = run_probe(health_probe.as_ref(), config.health_probe_timeout).await.is_ok();
                            if ok {
                                ext_probe_failures = 0;
                                publish(PenHealthSnapshot {
                                    state: PenHealthState::Healthy,
                                    pid: None,
                                    external: true,
                                    restart_count,
                                    consecutive_failures,
                                    last_exit: last_exit.clone(),
                                    next_retry_ms: None,
                                    uptime_ms: Some(attached_at.elapsed().as_millis() as u64),
                                });
                            } else {
                                ext_probe_failures = ext_probe_failures.saturating_add(1);
                                if ext_probe_failures >= unhealthy_threshold {
                                    // External daemon disappeared; fall through to spawn managed child.
                                    break;
                                }
                            }
                        }
                    }
                }
                if *shutdown_rx.borrow() {
                    publish(PenHealthSnapshot {
                        state: PenHealthState::Stopped,
                        pid: None,
                        external: false,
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

        publish(PenHealthSnapshot {
            state: PenHealthState::Starting,
            pid: None,
            external: false,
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
                    stderr_tail: None,
                });
                let state = if consecutive_failures >= config.max_consecutive_rapid_crashes {
                    PenHealthState::Degraded
                } else {
                    PenHealthState::Backoff
                };
                publish(PenHealthSnapshot {
                    state,
                    pid: None,
                    external: false,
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
                        external: false,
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
        let initial_child_alive = child.probe_health().await;
        let initial_probe_ok = match probe {
            Some(ref p) if initial_child_alive => {
                run_probe(p.as_ref(), config.health_probe_timeout)
                    .await
                    .is_ok()
            }
            _ => initial_child_alive,
        };
        let mut current_state = if initial_child_alive && initial_probe_ok {
            PenHealthState::Healthy
        } else {
            PenHealthState::Starting
        };
        let mut consecutive_probe_failures: u32 = 0;

        publish(PenHealthSnapshot {
            state: current_state,
            pid,
            external: false,
            restart_count,
            consecutive_failures,
            last_exit: last_exit.clone(),
            next_retry_ms: None,
            uptime_ms: Some(started_at.elapsed().as_millis() as u64),
        });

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
                            external: false,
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
                    let child_alive = child.probe_health().await;
                    let probe_ok = if !child_alive {
                        false
                    } else if let Some(ref p) = probe {
                        tokio::select! {
                            _ = shutdown_rx.changed() => {
                                if *shutdown_rx.borrow() {
                                    child.terminate().await;
                                    publish(PenHealthSnapshot {
                                        state: PenHealthState::Stopped,
                                        pid: None,
                                        external: false,
                                        restart_count,
                                        consecutive_failures,
                                        last_exit,
                                        next_retry_ms: None,
                                        uptime_ms: None,
                                    });
                                    return;
                                }
                                false
                            }
                            res = run_probe(p.as_ref(), config.health_probe_timeout) => res.is_ok(),
                        }
                    } else {
                        true
                    };

                    let ran = started_at.elapsed();
                    if child_alive && probe_ok {
                        consecutive_probe_failures = 0;
                        if ran >= config.stable_run_threshold {
                            consecutive_failures = 0;
                            backoff.reset();
                        }
                        current_state = PenHealthState::Healthy;
                    } else {
                        consecutive_probe_failures = consecutive_probe_failures.saturating_add(1);
                        if consecutive_probe_failures >= unhealthy_threshold {
                            current_state = PenHealthState::Degraded;
                        }
                    }

                    publish(PenHealthSnapshot {
                        state: current_state,
                        pid,
                        external: false,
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
            external: false,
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
                external: false,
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
                        stderr_tail: None,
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
                    stderr_tail: None,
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

    #[tokio::test]
    async fn hung_or_failing_probe_degrades_running_child_and_recovers_to_healthy() {
        let healthy_proc = Arc::new(AtomicBool::new(true));
        let terminated = Arc::new(AtomicBool::new(false));
        let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::RunUntilTerminated {
            pid: 7777,
            healthy: healthy_proc.clone(),
            terminated: terminated.clone(),
        }]));
        // Start with Failing so supervisor does not attach to a pre-existing external daemon.
        let probe = Arc::new(ToggleProbe::new(ProbeMode::Failing));

        let mut cfg = SupervisorConfig::new(
            PathBuf::from("/nonexistent/goat2-pen"),
            PathBuf::from("/tmp/pen-probe-test"),
            PenChannel::Release,
        );
        cfg.health_probe_interval = Duration::from_millis(15);
        cfg.health_probe_timeout = Duration::from_millis(30);
        cfg.unhealthy_threshold = 2;

        let sup = PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), probe.clone());
        let mut rx = sup.subscribe();

        // Wait until child is spawned and starts running.
        wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| s.pid == Some(7777)).await;
        assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

        // Probe succeeds -> Healthy.
        probe.set(ProbeMode::Healthy);
        let healthy = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
            s.state == PenHealthState::Healthy && s.pid == Some(7777)
        })
        .await;
        assert!(!healthy.external);

        // Probe hangs past health_probe_timeout -> transitions to Degraded without restarting child.
        probe.set(ProbeMode::Hung);
        let degraded = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
            s.state == PenHealthState::Degraded && s.pid == Some(7777)
        })
        .await;
        assert_eq!(degraded.restart_count, 0);

        // Probe recovers -> transitions back to Healthy with the same PID.
        probe.set(ProbeMode::Healthy);
        let recovered = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
            s.state == PenHealthState::Healthy && s.pid == Some(7777)
        })
        .await;
        assert_eq!(recovered.restart_count, 0);
        assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

        sup.stop().await;
        assert!(terminated.load(Ordering::SeqCst));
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
}
