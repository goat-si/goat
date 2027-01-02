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

use goat2_host_kit::scan_loop::{AdaptiveScanLoop, ScanCadence};
use goat2_mesh::pen::{PenChannel, PenNode};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};

mod external;
mod probe;
mod process;
use external::*;
pub use {probe::ControlSocketProbe, process::RealProcessSpawner};

/// How many probe intervals in a row (30 s by default) the host waits for the installed service or an unusable socket before
/// it steps in ([crate::pen_node::SwitchContext::overdue]).
pub const MAX_STANDBY_PROBES: u32 = 6;
/// How often in a row the host's child may fail before diagnostics say so.
pub const MAX_QUIET_START_FAILURES: u32 = 3;
/// The most of the child's last stderr line that diagnostics quote.
const MAX_QUOTED_STDERR_CHARS: usize = 200;

/// Maximum bytes retained from a supervised child's stderr tail.
pub const MAX_STDERR_TAIL_BYTES: usize = 4096;

/// After [HEALTH_PROBE_IDLE_STREAK] probes in a row found nothing new (healthy, or still stopped), probes back off to
/// this many probe intervals (Perf-R7). A failed probe brings back one probe per interval, so a wedged child is still
/// confirmed [SupervisorConfig::unhealthy_threshold] intervals apart; a child exit is seen at once; and
/// [PenSupervisor::probe_now] cuts an idle wait.
pub const HEALTH_PROBE_IDLE_FACTOR: u32 = 6;
pub const HEALTH_PROBE_IDLE_STREAK: u32 = 3;

/// The probe cadence of one supervisor state; its first probe comes one interval after it starts.
fn probe_scan(interval: Duration, wake: &Arc<Notify>) -> AdaptiveScanLoop {
    let cadence = ScanCadence {
        active: interval,
        idle: interval.saturating_mul(HEALTH_PROBE_IDLE_FACTOR),
        idle_streak: HEALTH_PROBE_IDLE_STREAK,
    };
    AdaptiveScanLoop::new(cadence, wake.clone()).with_first_pass_after(interval)
}

/// Boxed future alias used by [`HealthProbe`].
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub use crate::pen_node::{NodeAnswer, SwitchStep};
/// Status returned by probing an external local Pen daemon over its control socket (version, pid, features).
pub use goat2_mesh::pen::NodeStatus as ExternalPenStatus;

/// Probes whether the local Pen daemon is responsive (for example via its control socket).
pub trait HealthProbe: Send + Sync {
    fn check(&self) -> BoxFuture<'_, Result<(), String>>;
    fn status(&self) -> BoxFuture<'_, Result<ExternalPenStatus, String>> {
        Box::pin(async move {
            self.check().await?;
            Ok(ExternalPenStatus::default())
        })
    }
    /// Ends the external node with pid without marking it down (no op stop, so no down marker that a person's own
    /// goat2-pen down could be confused with).
    fn stop_external(&self, pid: Option<u32>) -> BoxFuture<'_, Result<(), String>> {
        let _ = pid;
        Box::pin(async { Ok(()) })
    }
    /// What answers (default: [Self::status] as a goat2-pen-rust node, its failure as absent).
    fn identify(&self) -> BoxFuture<'_, NodeAnswer> {
        Box::pin(async move {
            self.status()
                .await
                .map_or_else(NodeAnswer::Absent, NodeAnswer::Rust)
        })
    }
    /// Sends the Rust-only impl.yield; it stops a Rust node with no down marker.
    fn yield_rust(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Err("this probe cannot send impl.yield".into()) })
    }
}

/// Configuration for a host-managed `goat2-pen` supervisor.
/// Environment computed again at every spawn (docs/design/pen-lan-off.md: GOAT2_PEN_DIRECT follows the person's
/// setting and an open Add a machine dialog, so a restarted child never starts with a stale value).
#[derive(Clone)]
pub struct SpawnEnv(pub Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>);

impl std::fmt::Debug for SpawnEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpawnEnv(..)")
    }
}

/// Where the supervisor reports Pen problems (the host's diagnostics; None: none).
pub type PenReport = crate::pen_node::Report<Option<String>>;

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
    /// Environment set on the spawned command (the direct listener's GOAT2_PEN_DIRECT, docs/design/pen-lan-off.md).
    pub extra_env: Vec<(String, String)>,
    /// Environment read at each spawn and set after extra_env.
    pub spawn_env: Option<SpawnEnv>,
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
    /// Number of consecutive failed health probes before transitioning to [`PenHealthState::Degraded`]
    /// and restarting the child.
    pub unhealthy_threshold: u32,
    /// Maximum time to wait for graceful termination before force-killing the child.
    pub graceful_stop_timeout: Duration,
    /// Whether an OS service manager (launchd/systemd) manages the local Pen daemon, preventing
    /// the supervisor from spawning a competing unmanaged child when the daemon is stopped.
    pub external_service_managed: bool,
    /// Optional explicit version of the host's `goat2-pen-rust` (when unset, probed once via `<binary> version` so a
    /// strictly older daemon is moved onto it).
    pub bundled_version: Option<String>,
    pub report: Option<PenReport>,
}

impl SupervisorConfig {
    /// Creates a supervisor configuration with conservative production defaults.
    pub fn new(binary: PathBuf, pen_home: PathBuf, channel: PenChannel) -> Self {
        Self {
            binary,
            pen_home,
            channel,
            extra_args: Vec::new(),
            extra_env: Vec::new(),
            spawn_env: None,
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
            stable_run_threshold: Duration::from_secs(60),
            max_consecutive_rapid_crashes: 5,
            health_probe_interval: Duration::from_secs(5),
            health_probe_timeout: Duration::from_secs(2),
            unhealthy_threshold: 2,
            // Leaves ~2 s headroom inside host's 5.5 s PEN_STOP_BUDGET for SIGKILL + reap.
            graceful_stop_timeout: Duration::from_millis(3500),
            external_service_managed: false,
            bundled_version: None,
            report: None,
        }
    }

    /// Derives the supervisor configuration for a host data directory (matching `pen_service`).
    pub fn for_data_dir(data_dir: &Path, binary: PathBuf) -> Self {
        let channel = goat2_host_peer::pen::pen_channel(data_dir);
        let pen_home = data_dir.join("pen");
        Self::new(binary, pen_home, channel)
    }

    fn report(&self, problem: Option<String>) {
        if let Some(report) = &self.report {
            (report.0)(problem);
        }
    }

    /// This configuration for one spawn: spawn_env read now and appended to extra_env.
    fn for_spawn(&self) -> Self {
        let mut config = self.clone();
        if let Some(env) = &self.spawn_env {
            config.extra_env.extend((env.0)());
        }
        config
    }
}

pub use goat2_host_kit::backoff::BackoffPolicy;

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
    fn stderr_tail(&mut self) -> Option<String> {
        None
    }
}

/// Factory for spawning supervised Pen child processes (real OS child or deterministic mock).
pub trait ProcessSpawner: Send + Sync {
    fn spawn(&self, config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String>;
}

/// Handle to a running host-managed `goat2-pen` supervisor loop.
pub struct PenSupervisor {
    shutdown_tx: watch::Sender<bool>,
    health_rx: watch::Receiver<PenHealthSnapshot>,
    probe_wake: Arc<Notify>,
    task: Option<tokio::task::JoinHandle<()>>,
    cleanup_systemd_on_shutdown: bool,
}

impl PenSupervisor {
    /// Starts supervising `goat2-pen` using [`RealProcessSpawner::pen`] and [`ControlSocketProbe`].
    pub fn start(config: SupervisorConfig) -> Self {
        let probe = Arc::new(ControlSocketProbe::from_config(&config));
        Self::start_internal(
            config,
            Arc::new(RealProcessSpawner::pen()),
            Some(probe),
            true,
        )
    }

    /// Starts supervising with an injected [`ProcessSpawner`] (production or mock) and process-only
    /// liveness checks.
    pub fn start_with_spawner(config: SupervisorConfig, spawner: Arc<dyn ProcessSpawner>) -> Self {
        Self::start_internal(config, spawner, None, false)
    }

    /// Starts supervising with an injected [`ProcessSpawner`] and [`HealthProbe`].
    pub fn start_with_spawner_and_probe(
        config: SupervisorConfig,
        spawner: Arc<dyn ProcessSpawner>,
        probe: Arc<dyn HealthProbe>,
    ) -> Self {
        Self::start_internal(config, spawner, Some(probe), false)
    }

    fn start_internal(
        config: SupervisorConfig,
        spawner: Arc<dyn ProcessSpawner>,
        probe: Option<Arc<dyn HealthProbe>>,
        cleanup_systemd_on_shutdown: bool,
    ) -> Self {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let initial = PenHealthSnapshot {
            state: PenHealthState::Starting,
            ..PenHealthSnapshot::default()
        };
        let (health_tx, health_rx) = watch::channel(initial);
        let probe_wake = Arc::new(Notify::new());
        let task = tokio::spawn(run_supervisor_loop(
            config,
            spawner,
            probe,
            shutdown_rx,
            health_tx,
            probe_wake.clone(),
        ));
        Self {
            shutdown_tx,
            health_rx,
            probe_wake,
            task: Some(task),
            cleanup_systemd_on_shutdown,
        }
    }

    /// Probes at once when the supervisor waits at its idle cadence, e.g. after the host's Pen
    /// session registered or ended (Perf-R7).
    pub fn probe_now(&self) {
        self.probe_wake.notify_one();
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
        // Keep the JoinHandle in `self.task` across `.await` so dropping/cancelling `stop()`
        // (e.g. host PEN_STOP_BUDGET timeout) still triggers `Drop::drop` -> `task.abort()`.
        if let Some(task) = self.task.as_mut() {
            let _ = task.await;
        }
        self.task = None;
        #[cfg(target_os = "linux")]
        if self.cleanup_systemd_on_shutdown {
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                crate::pen_node::cleanup_linux_host_systemd_units(
                    &[],
                    crate::pen_node::SystemdLifecyclePhase::Shutdown,
                ),
            )
            .await;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = self.cleanup_systemd_on_shutdown;
    }
}

impl Drop for PenSupervisor {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

async fn run_supervisor_loop(
    config: SupervisorConfig,
    spawner: Arc<dyn ProcessSpawner>,
    probe: Option<Arc<dyn HealthProbe>>,
    mut shutdown_rx: watch::Receiver<bool>,
    health_tx: watch::Sender<PenHealthSnapshot>,
    probe_wake: Arc<Notify>,
) {
    let bundled_version = resolve_bundled_version(&config).await;
    let mut backoff = BackoffPolicy::new(
        config.initial_backoff,
        config.max_backoff,
        config.stable_run_threshold,
    );
    let mut restart_count: u64 = 0;
    let mut consecutive_failures: u32 = 0;
    let mut last_exit: Option<PenExitInfo> = None;
    // probe intervals in a row without a node to use
    let mut waited: u32 = 0;
    // the node runs as this host's child although a service is installed (SwitchStep::SpawnOwn)
    let mut own_child = false;
    let mut idle_wait: Option<AdaptiveScanLoop> = None;
    let service_owns = |own_child: bool| !own_child && external_service_installed(&config);
    let unhealthy_threshold = config.unhealthy_threshold.max(1);
    let probe_interval = config.health_probe_interval.max(Duration::from_millis(10));

    let publish = |snapshot: PenHealthSnapshot| {
        let _ = health_tx.send(snapshot);
    };
    let stopped_snap =
        |restart_count, consecutive_failures, last_exit: Option<PenExitInfo>| PenHealthSnapshot {
            state: PenHealthState::Stopped,
            pid: None,
            external: false,
            restart_count,
            consecutive_failures,
            last_exit,
            next_retry_ms: None,
            uptime_ms: None,
        };

    'run: loop {
        if *shutdown_rx.borrow() {
            publish(stopped_snap(restart_count, consecutive_failures, last_exit));
            return;
        }

        // Before spawning a child process, check whether an external Pen daemon is already alive on the control
        // socket. Attach to one in step with the host's goat2-pen-rust (Pen continuity); bring any other onto it.
        if let Some(ref health_probe) = probe {
            let answer = tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                        return;
                    }
                    NodeAnswer::Absent(String::new())
                }
                res = tokio::time::timeout(
                    config.health_probe_timeout.max(Duration::from_millis(5)),
                    health_probe.identify(),
                ) => res.unwrap_or_else(|_| NodeAnswer::Unverified("timed out".into())),
            };
            let external_alive = match switch_step(
                &config,
                health_probe.as_ref(),
                answer,
                bundled_version.as_deref(),
                own_child || waited >= MAX_STANDBY_PROBES,
            )
            .await
            {
                SwitchStep::Attach(_) => {
                    (own_child, waited) = (false, 0);
                    true
                }
                SwitchStep::Spawn => false,
                SwitchStep::SpawnOwn => {
                    own_child = true;
                    false
                }
                SwitchStep::Standby => {
                    publish(stopped_snap(restart_count, 0, last_exit.clone()));
                    // a node the person stopped waits for them, at the idle cadence
                    let stopped = stop_marker_present(&config.pen_home);
                    waited = if stopped { 0 } else { waited.saturating_add(1) };
                    let scan =
                        idle_wait.get_or_insert_with(|| probe_scan(probe_interval, &probe_wake));
                    scan.record(!stopped);
                    loop {
                        tokio::select! {
                            _ = shutdown_rx.changed() => {
                                if *shutdown_rx.borrow() {
                                    publish(stopped_snap(restart_count, 0, last_exit));
                                    return;
                                }
                            }
                            () = scan.next_pass() => break,
                        }
                    }
                    continue;
                }
            };
            idle_wait = None;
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

                let mut ext_scan = probe_scan(probe_interval, &probe_wake);
                let mut ext_probe_failures: u32 = 0;
                let mut attached_go: Option<bool> = None;

                loop {
                    tokio::select! {
                        _ = shutdown_rx.changed() => {
                            if *shutdown_rx.borrow() {
                                publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                                return;
                            }
                        }
                        () = ext_scan.next_pass() => {
                            let answer = tokio::time::timeout(config.health_probe_timeout.max(Duration::from_millis(5)), health_probe.identify()).await.ok();
                            let ok = matches!(answer, Some(NodeAnswer::Rust(_) | NodeAnswer::Go(_)));
                            let is_go = matches!(answer, Some(NodeAnswer::Go(_)));
                            if ok && *attached_go.get_or_insert(is_go) != is_go {
                                continue 'run; // the other program took the socket: the switch's rules decide again
                            }
                            ext_scan.record(!ok);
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
                                    // External daemon disappeared: the switch's rules decide again (a service that has to be
                                    // moved comes before a spawn).
                                    continue 'run;
                                }
                            }
                        }
                    }
                }
            }
        }

        // Respect deliberate stop (`down`/`left` markers) and OS service managers (launchd/systemd):
        // stay Stopped in standby rather than spawning a competing unmanaged child.
        if stop_marker_present(&config.pen_home) || service_owns(own_child) {
            consecutive_failures = 0;
            backoff.reset();
            publish(stopped_snap(restart_count, 0, last_exit.clone()));
            let mut standby_scan = probe_scan(probe_interval, &probe_wake);
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            publish(stopped_snap(restart_count, 0, last_exit));
                            return;
                        }
                    }
                    () = standby_scan.next_pass() => {
                        standby_scan.record(false);
                        if let Some(ref health_probe) = probe {
                            let external_alive = tokio::select! {
                                _ = shutdown_rx.changed() => {
                                    if *shutdown_rx.borrow() {
                                        publish(stopped_snap(restart_count, 0, last_exit));
                                        return;
                                    }
                                    false
                                }
                                res = run_probe(health_probe.as_ref(), config.health_probe_timeout) => res.is_ok(),
                            };
                            if external_alive {
                                break;
                            }
                        }
                        if !stop_marker_present(&config.pen_home)
                            && !external_service_installed(&config)
                        {
                            break;
                        }
                    }
                }
            }
            continue;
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

        let mut child = match spawner.spawn(&config.for_spawn()) {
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
                report_failures(&config, consecutive_failures, last_exit.as_ref());
                if wait_backoff_or_shutdown(delay, &mut shutdown_rx).await {
                    publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                    return;
                }
                continue;
            }
        };

        let started_at = Instant::now();
        let pid = child.pid();
        let initial_child_alive = child.probe_health().await;
        let initial_probe_ok = match probe {
            Some(ref p) if initial_child_alive => tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        child.terminate().await;
                        publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                        return;
                    }
                    false
                }
                res = run_probe(p.as_ref(), config.health_probe_timeout) => res.is_ok(),
            },
            _ => initial_child_alive,
        };
        let mut current_state = if initial_child_alive && initial_probe_ok {
            PenHealthState::Healthy
        } else {
            PenHealthState::Starting
        };
        let mut healthy_since: Option<Instant> = if initial_child_alive && initial_probe_ok {
            Some(started_at)
        } else {
            None
        };
        let mut stable_achieved = false;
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

        // The first periodic probe comes one interval after the start probe.
        let mut child_scan = probe_scan(probe_interval, &probe_wake);

        let exit_info = loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        child.terminate().await;
                        publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                        return;
                    }
                }
                exit = child.wait() => {
                    break exit;
                }
                () = child_scan.next_pass() => {
                    let child_alive = child.probe_health().await;
                    let probe_ok = if !child_alive {
                        false
                    } else if let Some(ref p) = probe {
                        tokio::select! {
                            _ = shutdown_rx.changed() => {
                                if *shutdown_rx.borrow() {
                                    child.terminate().await;
                                    publish(stopped_snap(restart_count, consecutive_failures, last_exit));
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

                    child_scan.record(!(child_alive && probe_ok));
                    if child_alive && probe_ok {
                        consecutive_probe_failures = 0;
                        let since = *healthy_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= config.stable_run_threshold {
                            stable_achieved = true;
                            consecutive_failures = 0;
                            backoff.reset();
                        }
                        current_state = PenHealthState::Healthy;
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
                    } else {
                        healthy_since = None;
                        consecutive_probe_failures = consecutive_probe_failures.saturating_add(1);
                        if consecutive_probe_failures >= unhealthy_threshold {
                            current_state = PenHealthState::Degraded;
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
                            // Yield once so watch subscribers can observe the Degraded transition
                            // before termination and Backoff overwrite the watch slot.
                            tokio::task::yield_now().await;
                            if *shutdown_rx.borrow() {
                                child.terminate().await;
                                publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                                return;
                            }
                            child.terminate().await;
                            if *shutdown_rx.borrow() {
                                publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                                return;
                            }
                            let stderr_tail = child.stderr_tail();
                            break PenExitInfo {
                                code: None,
                                reason: format!(
                                    "terminated wedged child after {consecutive_probe_failures} consecutive failed health probes"
                                ),
                                stderr_tail,
                            };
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
            }
        };

        // A clean exit 0 with a stop marker (`goat2-pen down` / `leave`) or an installed service (`--service`
        // refused start) is a deliberate stop: stay Stopped rather than crash-looping or undoing it. An exit 0 with
        // neither is unexpected and restarts with backoff below; waiting for a marker that never comes left the host's
        // Pen Stopped until the host restarted.
        if exit_info.code == Some(0)
            && (stop_marker_present(&config.pen_home) || service_owns(own_child))
        {
            consecutive_failures = 0;
            backoff.reset();
            last_exit = Some(exit_info);
            publish(stopped_snap(restart_count, 0, last_exit.clone()));
            if *shutdown_rx.borrow() {
                return;
            }
            let mut saw_marker = stop_marker_present(&config.pen_home);
            let mut standby_scan = probe_scan(probe_interval, &probe_wake);
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            publish(stopped_snap(restart_count, 0, last_exit));
                            return;
                        }
                    }
                    () = standby_scan.next_pass() => {
                        standby_scan.record(false);
                        let marker_now = stop_marker_present(&config.pen_home);
                        if marker_now {
                            saw_marker = true;
                        }
                        if let Some(ref health_probe) = probe {
                            let external_alive = tokio::select! {
                                _ = shutdown_rx.changed() => {
                                    if *shutdown_rx.borrow() {
                                        publish(stopped_snap(restart_count, 0, last_exit));
                                        return;
                                    }
                                    false
                                }
                                res = run_probe(health_probe.as_ref(), config.health_probe_timeout) => res.is_ok(),
                            };
                            if external_alive {
                                break;
                            }
                        }
                        if saw_marker && !marker_now && !service_owns(own_child) {
                            break;
                        }
                    }
                }
            }
            continue;
        }

        if stop_marker_present(&config.pen_home) || service_owns(own_child) {
            consecutive_failures = 0;
            backoff.reset();
            last_exit = Some(exit_info);
            continue;
        }

        // Healthy probes can be an idle interval apart (Perf-R7): a child healthy since before the threshold is stable.
        stable_achieved |=
            healthy_since.is_some_and(|since| since.elapsed() >= config.stable_run_threshold);
        let effective_run_for_backoff = if stable_achieved {
            config.stable_run_threshold
        } else {
            Duration::ZERO
        };
        if stable_achieved {
            consecutive_failures = 0;
        } else {
            consecutive_failures = consecutive_failures.saturating_add(1);
        }
        restart_count = restart_count.saturating_add(1);
        last_exit = Some(exit_info);
        let delay = backoff.next_delay(effective_run_for_backoff);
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

        report_failures(&config, consecutive_failures, last_exit.as_ref());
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

/// Says in diagnostics that the host's child keeps failing. The next switch step clears it or says it again.
fn report_failures(config: &SupervisorConfig, failures: u32, last_exit: Option<&PenExitInfo>) {
    if failures < MAX_QUIET_START_FAILURES {
        return;
    }
    let mut problem = format!("goat2-pen-rust failed {failures} times in a row");
    if let Some(exit) = last_exit {
        problem.push_str(&format!(" (last: {}", exit.reason));
        if let Some(line) = exit
            .stderr_tail
            .as_deref()
            .and_then(|tail| tail.lines().rev().find(|l| !l.trim().is_empty()))
        {
            let quoted: String = line.trim().chars().take(MAX_QUOTED_STDERR_CHARS).collect();
            problem.push_str(&format!(": {quoted}"));
        }
        problem.push(')');
    }
    config.report(Some(problem));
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
mod tests;
