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
mod fallback;
mod probe;
mod process;
use external::*;
pub use fallback::{MAX_RUST_STANDBY_PROBES, MAX_RUST_START_FAILURES};
pub use {probe::ControlSocketProbe, process::RealProcessSpawner};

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
    /// What answers, for GOAT_PEN_IMPL's rules (default: [Self::status] as a Go node, its failure as absent).
    fn identify(&self) -> BoxFuture<'_, NodeAnswer> {
        Box::pin(async move {
            self.status()
                .await
                .map_or_else(NodeAnswer::Absent, NodeAnswer::Go)
        })
    }
    /// Sends the Rust-only impl.yield (the default host's rollback branch); it stops a Rust node with no down marker.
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

/// Where the supervisor reports a Pen node behind the bundled goat2-pen (the host's diagnostics; None: in step).
#[derive(Clone)]
pub struct NodeReport(pub Arc<dyn Fn(Option<crate::diagnostics::PenNodeProblem>) + Send + Sync>);

impl std::fmt::Debug for NodeReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NodeReport(..)")
    }
}

/// Where the supervisor reports GOAT_PEN_IMPL problems (the host's diagnostics; None: none).
pub type ImplReport = crate::pen_node::Report<Option<String>>;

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
    /// Optional explicit version of the bundled `goat2-pen` binary (when unset, probed once via
    /// `<binary> version` so strictly-older external Pen daemons are upgraded on attach).
    pub bundled_version: Option<String>,
    /// Receives the external node's state against the bundled goat2-pen at every attach.
    pub node_report: Option<NodeReport>,
    /// This process's GOAT_PEN_IMPL by default: with Rust, the switch's precedence and no catch-up (Phase 0 blueprint).
    pub pen_impl: goat2_mesh::pen::PenImpl,
    pub impl_report: Option<ImplReport>,
    /// How Rust gives way to Go when it cannot run here (Phase 4b). None: Go runs, or `GOAT_PEN_IMPL=rust` forced Rust,
    /// which keeps its backoff and standby and never becomes Go.
    pub fallback: Option<crate::pen_node::FallbackPlan>,
    /// This host fell back to Go: a Go service that does not come back in time is not waited for (Go runs as a child).
    pub after_fallback: bool,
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
            graceful_stop_timeout: Duration::from_secs(5),
            external_service_managed: false,
            bundled_version: None,
            node_report: None,
            pen_impl: goat2_mesh::pen::impl_selection().requested,
            impl_report: None,
            fallback: None,
            after_fallback: goat2_mesh::pen::impl_fallback().is_some(),
        }
    }

    /// Derives the supervisor configuration for a host data directory (matching `pen_service`).
    pub fn for_data_dir(data_dir: &Path, binary: PathBuf) -> Self {
        let channel = goat2_host_peer::pen::pen_channel(data_dir);
        let pen_home = data_dir.join("pen");
        Self::new(binary, pen_home, channel)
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
    probe: Option<Arc<dyn HealthProbe>>,
    mut shutdown_rx: watch::Receiver<bool>,
    health_tx: watch::Sender<PenHealthSnapshot>,
    probe_wake: Arc<Notify>,
) {
    let bundled_version = resolve_bundled_version(&config).await;
    let mut node_restarted = false;
    let mut backoff = BackoffPolicy::new(
        config.initial_backoff,
        config.max_backoff,
        config.stable_run_threshold,
    );
    let mut restart_count: u64 = 0;
    let mut consecutive_failures: u32 = 0;
    let mut last_exit: Option<PenExitInfo> = None;
    let mut rust = fallback::RustAttempts::default();
    // Go runs as this host's child although a service is installed (SwitchStep::SpawnOwn, or after_fallback)
    let mut own_child = false;
    let service_owns = |own_child: bool| !own_child && external_service_installed(&config);
    let unhealthy_threshold = config.unhealthy_threshold.max(1);
    let probe_interval = config.health_probe_interval.max(Duration::from_millis(10));

    let publish = |snapshot: PenHealthSnapshot| {
        goat2_mesh::pen::report_pen_running(snapshot.state == PenHealthState::Healthy); // host_status.penImpl.blocked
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
        // socket. Attach to one in step with the bundled goat2-pen (Pen continuity); bring one behind it onto it.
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
            let external_status = match switch_step(
                &config,
                health_probe.as_ref(),
                answer,
                bundled_version.as_deref(),
            )
            .await
            {
                SwitchStep::Attach(status) => {
                    own_child = false;
                    Some(status)
                }
                SwitchStep::Spawn => None,
                SwitchStep::SpawnOwn => {
                    own_child = true;
                    None
                }
                SwitchStep::FallBack(f) => {
                    publish(stopped_snap(restart_count, 0, last_exit));
                    return fallback::fall_back(&config, f);
                }
                SwitchStep::Standby => {
                    publish(stopped_snap(restart_count, 0, last_exit.clone()));
                    if let Some(f) = rust.standby(&config) {
                        return fallback::fall_back(&config, f);
                    }
                    if wait_backoff_or_shutdown(probe_interval, &mut shutdown_rx).await {
                        publish(stopped_snap(restart_count, 0, last_exit));
                        return;
                    }
                    continue;
                }
            };
            let mut external_alive = external_status.is_some();
            if let Some(ref ext) = external_status
                && config.pen_impl == goat2_mesh::pen::PenImpl::Go
                && catch_up_node(
                    &config,
                    health_probe.as_ref(),
                    ext,
                    bundled_version.as_deref(),
                    &mut node_restarted,
                )
                .await
            {
                external_alive = false;
            }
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
                            let Some(ok) = crate::pen_node::attached_check(config.pen_impl, &config.pen_home, answer) else { continue 'run }; // the other implementation took the socket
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
                                    // External daemon disappeared: by default fall through to spawn managed child; with
                                    // Rust, the switch's rules decide again (rows 5 and 6 come before a spawn).
                                    if config.pen_impl == goat2_mesh::pen::PenImpl::Rust {
                                        if let Some(f) = rust.lost(&config, attached_at.elapsed()) { publish(stopped_snap(restart_count, 0, last_exit)); return fallback::fall_back(&config, f); }
                                        continue 'run;
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
                if *shutdown_rx.borrow() {
                    publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                    return;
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
            let mut waited = 0;
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            publish(stopped_snap(restart_count, 0, last_exit));
                            return;
                        }
                    }
                    () = standby_scan.next_pass() => {
                        standby_scan.record(config.after_fallback);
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
                        if stop_marker_present(&config.pen_home) {
                            waited = 0;
                        } else if !external_service_installed(&config) {
                            break;
                        } else if config.after_fallback {
                            waited += 1;
                            if waited >= MAX_RUST_STANDBY_PROBES {
                                tracing::warn!(target: "goat2_host::pen_supervisor", "the Go goat2-pen service did not come back after the fallback; running goat2-pen as this host's child");
                                own_child = true;
                                break;
                            }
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
                if let Some(f) =
                    fallback::child_failed(&config, consecutive_failures, last_exit.as_ref())
                {
                    publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                    return fallback::fall_back(&config, f);
                }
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
                        if saw_marker && !marker_now && !external_service_installed(&config) {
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

        if let Some(f) = fallback::child_failed(&config, consecutive_failures, last_exit.as_ref()) {
            publish(stopped_snap(restart_count, consecutive_failures, last_exit));
            return fallback::fall_back(&config, f);
        }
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
mod tests;
