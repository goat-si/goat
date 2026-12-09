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

/// Status returned by probing an external local Pen daemon over its control socket.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalPenStatus {
    pub version: Option<String>,
    pub pid: Option<u32>,
    /// The status op's feature list (None from a node older than the list).
    pub features: Option<Vec<String>>,
}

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

    async fn query_status(&self) -> Result<ExternalPenStatus, String> {
        let probe_fut = async {
            use tokio::io::{
                AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader,
            };

            let mut stream = goat2_mesh::pen::connect(&self.node)
                .await
                .map_err(|err| err.to_string())?;
            stream
                .write_all(b"{\"op\":\"status\"}\n")
                .await
                .map_err(|err| format!("control socket probe write failed: {err}"))?;
            stream
                .flush()
                .await
                .map_err(|err| format!("control socket probe flush failed: {err}"))?;

            let mut reader = BufReader::new(stream).take(64 * 1024);
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .await
                .map_err(|err| format!("control socket probe read failed: {err}"))?;
            if n == 0 {
                return Err("control socket closed before status reply".to_owned());
            }
            let value: serde_json::Value = serde_json::from_str(line.trim())
                .map_err(|err| format!("control socket status reply invalid JSON: {err}"))?;
            let obj = value
                .as_object()
                .ok_or_else(|| "control socket status reply is not a JSON object".to_owned())?;
            for key in ["err", "error"] {
                if let Some(msg) = obj.get(key).and_then(serde_json::Value::as_str)
                    && !msg.trim().is_empty()
                {
                    return Err(format!("control socket status error: {msg}"));
                }
            }
            let version = obj
                .get("version")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            let pid = obj
                .get("pid")
                .and_then(serde_json::Value::as_u64)
                .and_then(|p| u32::try_from(p).ok());
            let features = obj
                .get("features")
                .and_then(|f| serde_json::from_value::<Vec<String>>(f.clone()).ok());
            Ok(ExternalPenStatus {
                version,
                pid,
                features,
            })
        };

        match tokio::time::timeout(self.timeout, probe_fut).await {
            Ok(res) => res,
            Err(_) => Err("control socket probe timed out".to_owned()),
        }
    }
}

impl HealthProbe for ControlSocketProbe {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.query_status().await.map(|_| ()) })
    }

    fn status(&self) -> BoxFuture<'_, Result<ExternalPenStatus, String>> {
        Box::pin(async move { self.query_status().await })
    }

    /// SIGTERM to the pid the node's status reported: goat2-pen up --foreground ends cleanly on it and writes no down
    /// marker. Not on Windows (the supervisor leaves a Windows node alone).
    fn stop_external(&self, pid: Option<u32>) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            #[cfg(unix)]
            {
                let pid = pid
                    .and_then(|p| libc::pid_t::try_from(p).ok())
                    .filter(|p| *p > 1 && *p as u32 != std::process::id())
                    .ok_or("the node reported no pid to stop")?;
                // SAFETY: kill only sends SIGTERM to the pid the node itself reported moments ago.
                if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                Ok(())
            }
            #[cfg(not(unix))]
            {
                let _ = pid;
                Err("stopping an external node is not supported here".into())
            }
        })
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
        }
    }

    /// Derives the supervisor configuration for a host data directory (matching `pen_service`).
    pub fn for_data_dir(data_dir: &Path, binary: PathBuf) -> Self {
        let channel = crate::pen_service::pen_channel(data_dir);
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
    fn stderr_tail(&mut self) -> Option<String> {
        None
    }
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
    /// Production spawner invoking `<binary> up <PEN_UP_ARGS...> <extra_args...>`.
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
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = tokio::process::Command::new(&config.binary);
        cmd.no_console_window();
        if self.pen_subcommand {
            cmd.args(["up", "--foreground", "--service", "--zero-relay-anonymous"]);
            // A node with no relay in its config.json gets this build's channel relays (pen/internal/relays) unless a
            // person removed every relay on purpose (goat2-pen relay rm): without it a fresh install never opened a
            // relay uplink and "Connect device" found no relay a phone may dial (P0 2026-12-09). An environment
            // variable, so a goat2-pen without it (pen_binary may find one on PATH) still starts.
            cmd.env(config.channel.default_relays_env(), "1");
        }
        cmd.args(&config.extra_args)
            .envs(
                config
                    .extra_env
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str())),
            )
            .env(config.channel.home_env(), &config.pen_home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = goat2_engine_api::spawn_guard::OwnedChild::spawn(&mut cmd)
            .map_err(|err| format!("failed to spawn {}: {err}", config.binary.display()))?;
        let stderr_buf = Arc::new(std::sync::Mutex::new(VecDeque::with_capacity(
            MAX_STDERR_TAIL_BYTES,
        )));
        let stderr_task = spawn_stderr_drain(child.stderr.take(), Arc::clone(&stderr_buf));
        Ok(Box::new(RealPenProcess {
            child,
            #[cfg(unix)]
            graceful_stop_timeout: config.graceful_stop_timeout,
            stderr_buf,
            stderr_task,
            last_stderr_tail: None,
        }))
    }
}

fn spawn_stderr_drain(
    stderr: Option<tokio::process::ChildStderr>,
    buf: Arc<std::sync::Mutex<VecDeque<u8>>>,
) -> Option<tokio::task::JoinHandle<()>> {
    let mut stderr = stderr?;
    Some(tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        let mut chunk = [0u8; 1024];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut tail = buf.lock().unwrap_or_else(|e| e.into_inner());
                    for &b in &chunk[..n] {
                        if tail.len() == MAX_STDERR_TAIL_BYTES {
                            tail.pop_front();
                        }
                        tail.push_back(b);
                    }
                }
            }
        }
    }))
}

struct RealPenProcess {
    child: goat2_engine_api::spawn_guard::OwnedChild,
    #[cfg(unix)]
    graceful_stop_timeout: Duration,
    stderr_buf: Arc<std::sync::Mutex<VecDeque<u8>>>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    last_stderr_tail: Option<String>,
}

impl RealPenProcess {
    async fn drain_stderr_bounded(&mut self, timeout: Duration) -> Option<String> {
        if let Some(mut handle) = self.stderr_task.take()
            && tokio::time::timeout(timeout, &mut handle).await.is_err()
        {
            handle.abort();
        }
        let tail = {
            let buf = self.stderr_buf.lock().unwrap_or_else(|e| e.into_inner());
            let bytes: Vec<u8> = buf.iter().copied().collect();
            String::from_utf8_lossy(&bytes).trim().to_owned()
        };
        if tail.is_empty() { None } else { Some(tail) }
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
                    let stderr_tail = self.drain_stderr_bounded(Duration::from_millis(500)).await;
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
                    let stderr_tail = self.drain_stderr_bounded(Duration::from_millis(500)).await;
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
                    self.last_stderr_tail =
                        self.drain_stderr_bounded(Duration::from_millis(50)).await;
                    return;
                }
            }
            let _ = self.child.start_kill();
            let _ = self.child.wait().await;
            self.last_stderr_tail = self.drain_stderr_bounded(Duration::from_millis(50)).await;
        })
    }

    fn stderr_tail(&mut self) -> Option<String> {
        self.last_stderr_tail.take()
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

fn stop_marker_present(pen_home: &Path) -> bool {
    pen_home.join("down").exists() || pen_home.join("left").exists()
}

fn external_service_installed(config: &SupervisorConfig) -> bool {
    config.external_service_managed || service_file(config).is_some()
}

/// The launchd job or systemd unit goat2-pen up installed for this node: only for the channel's default folder
/// (~/.goat2/pen, ~/.goat2-dev/pen), the only one Pen gives a service.
fn service_file(
    config: &SupervisorConfig,
) -> Option<(PathBuf, goat2_host_mesh::pen_node::ServiceFile)> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let product = match config.channel {
        PenChannel::Release => ".goat2",
        PenChannel::Dev => ".goat2-dev",
    };
    if config.pen_home != home.join(product).join("pen") {
        return None;
    }
    let file = goat2_host_mesh::pen_node::service_file(config.channel, &home)?;
    Some((home, file))
}

/// Brings a running node that is behind the bundled goat2-pen onto it, at most once per supervisor, and reports the
/// node's state. A service-managed node gets its definition pointed at the bundled goat2-pen and restarted; another
/// node is stopped so the supervisor starts the bundled one. True when the node was stopped or restarted.
async fn catch_up_node(
    config: &SupervisorConfig,
    probe: &dyn HealthProbe,
    ext: &ExternalPenStatus,
    bundled: Option<&str>,
    tried: &mut bool,
) -> bool {
    use goat2_host_mesh::pen_node::{self, Stale};
    let report = |problem| {
        if let Some(r) = &config.node_report {
            (r.0)(problem);
        }
    };
    let stale = pen_node::staleness(ext.version.as_deref(), ext.features.as_deref(), bundled);
    let (Some(stale), Some(bundled)) = (stale, bundled) else {
        report(None);
        return false;
    };
    let problem = |action: String| crate::diagnostics::PenNodeProblem {
        kind: match stale {
            Stale::Older => "older",
            Stale::NoServiceDial => "no_service_dial",
        }
        .into(),
        running_version: ext.version.clone(),
        bundled_version: bundled.strip_prefix("pen ").unwrap_or(bundled).to_owned(),
        action,
    };
    let service = service_file(config);
    let left = if *tried {
        Some("left alone: still behind after one restart by this host")
    } else if cfg!(windows) || (config.external_service_managed && service.is_none()) {
        Some("left alone: restart it with goat2-pen down, then goat2-pen up")
    } else {
        None
    };
    if let Some(left) = left {
        report(Some(problem(left.into())));
        return false;
    }
    *tried = true;
    report(Some(problem(
        "restarting it onto the bundled goat2-pen".into(),
    )));
    let done = match service {
        Some((home, file)) => {
            let commands = pen_node::SystemCommands;
            let ready = ProbeReady {
                probe,
                timeout: config.health_probe_timeout,
                old_pid: ext.pid,
            };
            pen_node::refresh_service(&file, &config.binary, &home, &commands, &ready)
                .await
                .map(|r| format!("{r:?}"))
        }
        None => stop_unmanaged(config, probe, ext.pid).await,
    };
    match done {
        Ok(done) => {
            tracing::info!(running = ?ext.version, bundled, %done, "restarted the Pen node onto the bundled goat2-pen");
            true
        }
        Err(err) => {
            report(Some(problem(format!("restart failed: {err}"))));
            false
        }
    }
}

/// A restarted service node is up once a node other than the old pid answers status, within 20 s.
struct ProbeReady<'a> {
    probe: &'a dyn HealthProbe,
    timeout: Duration,
    old_pid: Option<u32>,
}

impl goat2_host_mesh::pen_node::NodeReady for ProbeReady<'_> {
    fn wait_ready<'b>(&'b self) -> BoxFuture<'b, bool> {
        Box::pin(async move {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                let status = tokio::time::timeout(self.timeout, self.probe.status()).await;
                if let Ok(Ok(s)) = status
                    && (s.pid.is_none() || s.pid != self.old_pid)
                {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            false
        })
    }
}

/// Stops a node no service manager runs, so the supervisor starts the bundled goat2-pen; an error when it still
/// answers after the graceful stop time.
async fn stop_unmanaged(
    config: &SupervisorConfig,
    probe: &dyn HealthProbe,
    pid: Option<u32>,
) -> Result<String, String> {
    probe.stop_external(pid).await?;
    let deadline = Instant::now() + config.graceful_stop_timeout;
    while run_probe(probe, config.health_probe_timeout).await.is_ok() {
        if Instant::now() >= deadline {
            return Err("the node still answers after it was asked to stop".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok("stopped it".into())
}

async fn resolve_bundled_version(config: &SupervisorConfig) -> Option<String> {
    if let Some(ref v) = config.bundled_version {
        return Some(v.clone());
    }
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut cmd = tokio::process::Command::new(&config.binary);
    cmd.no_console_window();
    cmd.arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let out = tokio::time::timeout(Duration::from_secs(2), child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    goat2_fleet::auto_update::compare_versions(&ver, &ver).map(|_| ver)
}

async fn run_supervisor_loop(
    config: SupervisorConfig,
    spawner: Arc<dyn ProcessSpawner>,
    probe: Option<Arc<dyn HealthProbe>>,
    mut shutdown_rx: watch::Receiver<bool>,
    health_tx: watch::Sender<PenHealthSnapshot>,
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

    loop {
        if *shutdown_rx.borrow() {
            publish(stopped_snap(restart_count, consecutive_failures, last_exit));
            return;
        }

        // Before spawning a child process, check whether an external Pen daemon is already alive on the control
        // socket. Attach to one in step with the bundled goat2-pen (Pen continuity); bring one behind it onto it.
        if let Some(ref health_probe) = probe {
            let external_status = tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                        return;
                    }
                    None
                }
                res = tokio::time::timeout(
                    config.health_probe_timeout.max(Duration::from_millis(5)),
                    health_probe.status(),
                ) => res.ok().and_then(Result::ok),
            };
            let mut external_alive = external_status.is_some();
            if let Some(ref ext) = external_status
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

                let mut ext_timer = tokio::time::interval(probe_interval);
                ext_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                ext_timer.tick().await;
                let mut ext_probe_failures: u32 = 0;

                loop {
                    tokio::select! {
                        _ = shutdown_rx.changed() => {
                            if *shutdown_rx.borrow() {
                                publish(stopped_snap(restart_count, consecutive_failures, last_exit));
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
                    publish(stopped_snap(restart_count, consecutive_failures, last_exit));
                    return;
                }
            }
        }

        // Respect deliberate stop (`down`/`left` markers) and OS service managers (launchd/systemd):
        // stay Stopped in standby rather than spawning a competing unmanaged child.
        if stop_marker_present(&config.pen_home) || external_service_installed(&config) {
            consecutive_failures = 0;
            backoff.reset();
            publish(stopped_snap(restart_count, 0, last_exit.clone()));
            let mut standby_timer = tokio::time::interval(probe_interval);
            standby_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            standby_timer.tick().await;
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            publish(stopped_snap(restart_count, 0, last_exit));
                            return;
                        }
                    }
                    _ = standby_timer.tick() => {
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

        let mut probe_timer = tokio::time::interval(probe_interval);
        probe_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume immediate first tick; we already probed on start.
        probe_timer.tick().await;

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
                _ = probe_timer.tick() => {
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

        // A clean exit 0 signals a deliberate stop (`goat2-pen down` / `leave` or `--service`
        // refused start). Stay Stopped rather than crash-looping or undoing the user's stop.
        if exit_info.code == Some(0) {
            consecutive_failures = 0;
            backoff.reset();
            last_exit = Some(exit_info);
            publish(stopped_snap(restart_count, 0, last_exit.clone()));
            if *shutdown_rx.borrow() {
                return;
            }
            let mut saw_marker = stop_marker_present(&config.pen_home);
            let mut standby_timer = tokio::time::interval(probe_interval);
            standby_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            standby_timer.tick().await;
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            publish(stopped_snap(restart_count, 0, last_exit));
                            return;
                        }
                    }
                    _ = standby_timer.tick() => {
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

        if stop_marker_present(&config.pen_home) || external_service_installed(&config) {
            consecutive_failures = 0;
            backoff.reset();
            last_exit = Some(exit_info);
            continue;
        }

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
    async fn the_pen_node_starts_with_the_channels_default_relays() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let calls = dir.path().join("calls");
        let fake = dir.path().join("goat2-pen");
        // Every call appends its arguments and the variable; the supervisor asks `version` before it starts `up`.
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\necho \"$* | $GOAT2_PEN_DEFAULT_RELAYS\" >> '{}'\n[ \"$1\" = up ] || exit 0\ntrap 'exit 0' TERM INT\nwhile true; do sleep 1; done\n",
                calls.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cfg = SupervisorConfig::new(fake, dir.path().join("pen"), PenChannel::Release);
        cfg.graceful_stop_timeout = Duration::from_secs(2);
        let sup = PenSupervisor::start_with_spawner(cfg, Arc::new(RealProcessSpawner::pen()));
        // Bounded wait for the child's proof that it started, before anything else.
        let up_call = || {
            std::fs::read_to_string(&calls)
                .unwrap_or_default()
                .lines()
                .find(|l| l.starts_with("up "))
                .map(str::to_owned)
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let up = loop {
            if let Some(up) = up_call() {
                break up;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the fake goat2-pen never started as up"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        };
        tokio::time::timeout(Duration::from_secs(5), sup.stop())
            .await
            .expect("supervisor stop completes within deadline");
        assert_eq!(up, "up --foreground --service --zero-relay-anonymous | 1");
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
        let spawned =
            wait_for_snapshot(&mut rx, Duration::from_secs(10), |s| s.pid.is_some()).await;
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
        assert_eq!(crate::server::process_gone(old_pid), Some(true));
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
        assert_eq!(crate::server::process_gone(new_pid), Some(true));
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
    async fn clean_exit_zero_stays_stopped_and_does_not_respawn() {
        let dir = tempfile::tempdir().unwrap();
        let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::ExitImmediately(
            PenExitInfo {
                code: Some(0),
                reason: "exited cleanly".into(),
                stderr_tail: None,
            },
        )]));

        let mut cfg = SupervisorConfig::new(
            PathBuf::from("/nonexistent/goat2-pen"),
            dir.path().join("pen"),
            PenChannel::Release,
        );
        cfg.initial_backoff = Duration::from_millis(15);
        cfg.max_backoff = Duration::from_millis(60);
        cfg.health_probe_interval = Duration::from_millis(15);

        let sup = PenSupervisor::start_with_spawner(cfg, spawner.clone());
        let mut rx = sup.subscribe();

        let stopped = wait_for_snapshot(&mut rx, Duration::from_secs(5), |s| {
            s.state == PenHealthState::Stopped && s.last_exit.is_some()
        })
        .await;
        assert_eq!(stopped.pid, None);
        assert_eq!(stopped.restart_count, 0);
        assert_eq!(stopped.consecutive_failures, 0);
        assert_eq!(stopped.last_exit.as_ref().and_then(|e| e.code), Some(0));
        assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

        // Stay Stopped across multiple probe/backoff intervals without respawning.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let still_stopped = sup.snapshot();
        assert_eq!(still_stopped.state, PenHealthState::Stopped);
        assert_eq!(still_stopped.pid, None);
        assert_eq!(still_stopped.restart_count, 0);
        assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);

        sup.stop().await;
        assert_eq!(rx.borrow().state, PenHealthState::Stopped);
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

    #[cfg(unix)]
    #[tokio::test]
    async fn control_socket_probe_rejects_wedged_accept_only_socket_and_accepts_status_reply() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
        use tokio::net::UnixListener;

        let dir = tempfile::Builder::new()
            .prefix("penp")
            .tempdir_in("/tmp")
            .expect("short /tmp tempdir for unix socket");
        std::fs::write(dir.path().join("channel"), "release\n").expect("write channel marker");

        let node = PenNode {
            dir: dir.path().to_path_buf(),
            channel: PenChannel::Release,
        };
        let sock_path = node.socket_path();

        // 1. Accept-only silent server (simulating a wedged control handler) must time out.
        let listener = UnixListener::bind(&sock_path).expect("bind wedged socket");
        let wedged_server = tokio::spawn(async move {
            if let Ok((_stream, _addr)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });

        let probe = ControlSocketProbe::new(node.clone(), Duration::from_millis(80));
        let err = probe
            .check()
            .await
            .expect_err("accept-only silent socket must fail status probe");
        assert!(
            err.contains("timed out"),
            "expected timeout error for wedged socket, got: {err}"
        );
        wedged_server.abort();
        let _ = wedged_server.await;
        let _ = std::fs::remove_file(&sock_path);

        // 2. Responsive server replying with status JSON must succeed.
        let listener = UnixListener::bind(&sock_path).expect("bind healthy socket");
        let healthy_server = tokio::spawn(async move {
            let (stream, _addr) = listener.accept().await.expect("accept status probe");
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut req = String::new();
            let n = reader.read_line(&mut req).await.expect("read status req");
            assert!(n > 0);
            let parsed: serde_json::Value =
                serde_json::from_str(req.trim()).expect("valid json request");
            assert_eq!(parsed.get("op").and_then(|v| v.as_str()), Some("status"));
            write_half
                .write_all(b"{\"pid\":123}\n")
                .await
                .expect("write status reply");
            write_half.flush().await.expect("flush status reply");
        });

        let probe = ControlSocketProbe::new(node, Duration::from_secs(2));
        probe
            .check()
            .await
            .expect("responsive status server must pass probe");
        healthy_server.await.expect("healthy server task");
        let _ = std::fs::remove_file(&sock_path);

        // 3. Server returning a non-empty error field must fail.
        let listener = UnixListener::bind(&sock_path).expect("bind error socket");
        let err_server = tokio::spawn(async move {
            let (stream, _addr) = listener.accept().await.expect("accept error probe");
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut req = String::new();
            let _ = reader.read_line(&mut req).await;
            write_half
                .write_all(b"{\"err\":\"daemon wedged\"}\n")
                .await
                .expect("write err reply");
            write_half.flush().await.expect("flush err reply");
        });

        let err = probe
            .check()
            .await
            .expect_err("non-empty err field must fail probe");
        assert!(
            err.contains("daemon wedged"),
            "expected status error message, got: {err}"
        );
        err_server.await.expect("error server task");
    }

    struct VersionedProbe {
        alive: AtomicBool,
        stops: AtomicUsize,
        version: Option<String>,
        features: Option<Vec<String>>,
        /// A person's goat2-pen down that lands while the host stops the node: it writes this folder's down marker.
        person_downs: Option<PathBuf>,
    }
    impl HealthProbe for VersionedProbe {
        fn check(&self) -> BoxFuture<'_, Result<(), String>> {
            let ok = self.alive.load(Ordering::SeqCst);
            Box::pin(async move { if ok { Ok(()) } else { Err("stopped".into()) } })
        }
        fn status(&self) -> BoxFuture<'_, Result<ExternalPenStatus, String>> {
            let ok = self.alive.load(Ordering::SeqCst);
            let version = self.version.clone();
            let features = self.features.clone();
            Box::pin(async move {
                if ok {
                    Ok(ExternalPenStatus {
                        version,
                        pid: Some(77),
                        features,
                    })
                } else {
                    Err("stopped".into())
                }
            })
        }
        fn stop_external(&self, pid: Option<u32>) -> BoxFuture<'_, Result<(), String>> {
            assert_eq!(pid, Some(77), "the pid the node reported");
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.alive.store(false, Ordering::SeqCst);
            if let Some(home) = &self.person_downs {
                std::fs::write(home.join("down"), "").unwrap();
            }
            Box::pin(async { Ok(()) })
        }
    }

    fn stale_probe(person_downs: Option<PathBuf>) -> Arc<VersionedProbe> {
        Arc::new(VersionedProbe {
            alive: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
            version: None,
            features: Some(vec!["invite.subject/1".into()]),
            person_downs,
        })
    }

    // A node without a version and without service.dial (from before PERF-P1-01) is stopped by its pid (no down
    // marker), the bundled goat2-pen starts, and diagnostics hear about it.
    #[tokio::test]
    async fn external_pen_without_service_dial_is_replaced_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::RunUntilTerminated {
            pid: 88,
            healthy: Arc::new(AtomicBool::new(true)),
            terminated: Arc::new(AtomicBool::new(false)),
        }]));
        let probe = stale_probe(None);
        let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = reports.clone();
        let mut cfg =
            SupervisorConfig::new("/bin/pen".into(), dir.path().into(), PenChannel::Release);
        cfg.bundled_version = Some("pen 0.1.0-nightly.20261207.5".into());
        cfg.health_probe_interval = Duration::from_millis(20);
        cfg.node_report = Some(NodeReport(Arc::new(move |p| sink.lock().unwrap().push(p))));
        let sup = PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), probe.clone());
        let mut rx = sup.subscribe();
        wait_for_snapshot(&mut rx, Duration::from_secs(3), |s| {
            s.pid.is_some() && !s.external
        })
        .await;
        assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
        assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);
        let reports = reports.lock().unwrap().clone();
        let first = reports.first().cloned().flatten().expect("a report");
        assert!(first.kind == "no_service_dial" && first.running_version.is_none());
        sup.stop().await;
    }

    // A person's goat2-pen down that lands during the host's stop wins: its down marker stays and nothing starts.
    #[tokio::test]
    async fn a_persons_down_during_the_catch_up_keeps_pen_down() {
        let dir = tempfile::tempdir().unwrap();
        let spawner = Arc::new(MockSpawner::new(vec![]));
        let probe = stale_probe(Some(dir.path().into()));
        let mut cfg =
            SupervisorConfig::new("/bin/pen".into(), dir.path().into(), PenChannel::Release);
        cfg.bundled_version = Some("pen 0.1.0-nightly.20261207.5".into());
        cfg.health_probe_interval = Duration::from_millis(20);
        let sup = PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), probe.clone());
        let mut rx = sup.subscribe();
        wait_for_snapshot(&mut rx, Duration::from_secs(3), |s| {
            s.state == PenHealthState::Stopped
        })
        .await;
        assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
        assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);
        assert!(dir.path().join("down").exists());
        sup.stop().await;
    }

    #[tokio::test]
    async fn external_pen_attaches_when_current_and_restarts_only_when_strictly_older() {
        // Matching version -> attach without restarting (0 stops, 0 spawns).
        let dir = tempfile::tempdir().unwrap();
        let spawner = Arc::new(MockSpawner::new(vec![MockBehavior::RunUntilTerminated {
            pid: 88,
            healthy: Arc::new(AtomicBool::new(true)),
            terminated: Arc::new(AtomicBool::new(false)),
        }]));
        let same_probe = Arc::new(VersionedProbe {
            alive: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
            version: Some("pen 0.1.0-nightly.20261205.6".into()),
            features: None,
            person_downs: None,
        });
        let mut cfg =
            SupervisorConfig::new("/bin/pen".into(), dir.path().into(), PenChannel::Release);
        cfg.bundled_version = Some("pen 0.1.0-nightly.20261205.6".into());
        cfg.health_probe_interval = Duration::from_millis(20);
        let sup = PenSupervisor::start_with_spawner_and_probe(
            cfg.clone(),
            spawner.clone(),
            same_probe.clone(),
        );
        let mut rx = sup.subscribe();
        let snap = wait_for_snapshot(&mut rx, Duration::from_secs(3), |s| {
            s.state == PenHealthState::Healthy && s.external
        })
        .await;
        assert!(
            snap.external
                && same_probe.stops.load(Ordering::SeqCst) == 0
                && spawner.spawns.load(Ordering::SeqCst) == 0
        );
        sup.stop().await;

        // Strictly older running Pen -> stops external and spawns bundled binary.
        let older_probe = Arc::new(VersionedProbe {
            alive: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
            version: Some("pen 0.1.0-nightly.20261205.3".into()),
            features: None,
            person_downs: None,
        });
        let sup2 =
            PenSupervisor::start_with_spawner_and_probe(cfg, spawner.clone(), older_probe.clone());
        let mut rx2 = sup2.subscribe();
        let upgraded = wait_for_snapshot(&mut rx2, Duration::from_secs(3), |s| {
            s.pid.is_some() && !s.external
        })
        .await;
        assert!(
            !upgraded.external
                && older_probe.stops.load(Ordering::SeqCst) == 1
                && spawner.spawns.load(Ordering::SeqCst) == 1
        );
        sup2.stop().await;
    }
}
