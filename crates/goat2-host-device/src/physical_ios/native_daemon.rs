//! Supervisor for the private `agent-iphone serve` daemon behind
//! [`super::native_backend::NativeRustIosBackend`].
//!
//! `goat2-phone`'s own lazy spawn starts the daemon without `--token-file` and drops its
//! readiness line, so the loopback WebSocket (`/stream` live video, `/input` live touch) would be
//! unreachable. This supervisor owns the child instead and the adapter attaches to its socket:
//!
//! - one private `0700` runtime directory per backend, created atomically and kept short so the
//!   socket path fits `sockaddr_un` (104 bytes on macOS);
//! - `agent-iphone serve --socket <dir>/d.sock --token-file <dir>/ws.token --ws-port 0`, spawned under
//!   the process-wide spawn lock with the host runtime environment scrubbed;
//! - a bounded (time and bytes) read of the first stdout line, `{"status":"ready","wsAddr":...}`;
//!   the address must be numeric loopback, the token file a private regular non-symlink file;
//! - stdout drained afterwards so the daemon never blocks or dies on a full or closed pipe;
//! - bounded kill + reap on shutdown and drop, failed starts back off instead of re-provisioning on
//!   every call.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use goat2_engine_api::vault_fence::HostFolder;
#[cfg(unix)]
use goat2_phone::GRACEFUL_SHUTDOWN_GRACE;
use goat2_phone::provision::{dev_bin_override_from_env, dev_dex_override_from_env};
use goat2_phone::{
    ProvisionError, ProvisionRequest, SidecarFailure, SidecarFailureKind, StderrRingBuffer,
    TargetPlatform, provision_sidecar,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Child;
use tokio::sync::Mutex;

use super::PhysicalIosError;

/// Wait for the daemon's readiness line after spawn.
pub(crate) const DAEMON_READY_TIMEOUT: Duration = Duration::from_secs(10);
/// Bounded wait for the daemon to exit after force-kill (`SIGKILL`).
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
/// Idle window during which recent `screen.phone()` activity protects a shared daemon from
/// `PhysicalIosService` idle reclamation.
const SHARED_IDLE_GRACE: Duration = Duration::from_secs(300);
/// A failed start (no binary, offline, bad pin, crash) is not retried sooner than this.
pub(crate) const START_RETRY_BACKOFF: Duration = Duration::from_secs(15);
/// Hard cap on the readiness line.
const MAX_READY_LINE_BYTES: u64 = 64 * 1024;
/// Hard cap on the WebSocket token file.
const MAX_TOKEN_BYTES: u64 = 4 * 1024;
/// `sockaddr_un.sun_path` is 104 bytes on macOS (108 on Linux); stay under the smaller one.
const MAX_SOCKET_PATH_BYTES: usize = 100;

/// Environment variable that opts out of downloading the pinned `agent-iphone` release.
pub(crate) const AUTO_INSTALL_ENV: &str = goat2_phone::AUTO_INSTALL_ENV;

/// Native mode needs the binary, and nothing bundles it yet, so auto-install of the SHA-256
/// pinned public release is on unless `GOAT2_PHONE_AUTO_INSTALL` explicitly says no.
pub(crate) fn native_auto_install(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => true,
        Some(v) if v.is_empty() => true,
        Some(v) => !matches!(v.as_str(), "0" | "false" | "no" | "off"),
    }
}

/// Loopback WebSocket address and bearer token of a running daemon.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DaemonWsEndpoint {
    pub(crate) addr: SocketAddr,
    pub(crate) token: String,
}

impl std::fmt::Debug for DaemonWsEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DaemonWsEndpoint")
            .field("addr", &self.addr)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl DaemonWsEndpoint {
    /// `/stream?deviceId=`: the daemon starts DisplayService video for the first viewer.
    pub(crate) fn stream_url(&self, device_id: &str) -> String {
        let id: String = url::form_urlencoded::byte_serialize(device_id.as_bytes()).collect();
        format!("ws://{}/stream?deviceId={id}", self.addr)
    }
    /// `/input`: `{deviceId, controlEpoch, event}` live input messages. No `deviceId` query: on
    /// alpha.2 that form also subscribes the socket to video.
    pub(crate) fn input_url(&self) -> String {
        format!("ws://{}/input", self.addr)
    }
}

/// Where the supervised daemon's binary comes from.
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub data_dir: PathBuf,
    pub host_exe: Option<PathBuf>,
    pub dex_path: Option<PathBuf>,
    pub auto_install: bool,
    /// Run this executable directly, skipping provisioning (tests).
    pub executable_override: Option<PathBuf>,
}

impl DaemonConfig {
    pub fn for_data_dir(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            host_exe: std::env::current_exe().ok(),
            dex_path: None,
            auto_install: native_auto_install(std::env::var(AUTO_INSTALL_ENV).ok().as_deref()),
            executable_override: None,
        }
    }

    pub(crate) fn from_sidecar(cfg: &goat2_phone::SidecarConfig) -> Self {
        Self {
            data_dir: cfg.data_dir.clone().unwrap_or_else(default_data_dir),
            host_exe: cfg.host_exe.clone(),
            dex_path: cfg.dex_path.clone(),
            auto_install: native_auto_install(std::env::var(AUTO_INSTALL_ENV).ok().as_deref()),
            executable_override: None,
        }
    }
}

fn default_data_dir() -> PathBuf {
    if let Some(dir) = goat2_engine_api::home::data_dir_env() {
        return PathBuf::from(dir);
    }
    goat2_engine_api::home::host_home()
        .map(|home| home.join(".goat2"))
        .unwrap_or_else(|| std::env::temp_dir().join("goat2"))
}

/// A folder that nobody else made or can open.
fn is_own_private_dir(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: infallible query.
        let is_own = meta.uid() == unsafe { libc::geteuid() };
        meta.file_type().is_dir() && is_own && meta.mode() & 0o777 == 0o700
    }
    #[cfg(not(unix))]
    {
        meta.file_type().is_dir()
    }
}

/// A short private runtime folder, which the first start makes ([NativeDaemon::create_run_dir]).
pub(crate) fn reserve_runtime_dir() -> std::io::Result<HostFolder> {
    const PREFIX: &str = "g2p-";
    let preferred = std::env::temp_dir();
    // As long as the names that [HostFolder] gives.
    let socket = preferred.join(format!("{PREFIX}{:016}", 0)).join("d.sock");
    let is_long = cfg!(unix) && socket.as_os_str().len() > MAX_SOCKET_PATH_BYTES;
    let parent = if is_long {
        Path::new("/tmp")
    } else {
        &preferred
    };
    HostFolder::reserve_in(parent, PREFIX)
}

struct Running {
    child: Child,
    /// The daemon's process tree (Windows job; Unix: the process group it leads).
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    /// Guard arguments it was started with ([goat2_phone::PhoneGuardToggles::serve_args]).
    serve_args: Vec<&'static str>,
    endpoint: DaemonWsEndpoint,
    drain: tokio::task::JoinHandle<()>,
    stderr_drain: Option<tokio::task::JoinHandle<()>>,
    /// Records the daemon's process group in host.json while it runs: its stdin is null, so if the
    /// host is SIGKILLed before it ends the daemon, the app or the next host start must (A9).
    _group: Option<goat2_engine_api::owned_groups::OwnedGroup>,
}

/// Sends `SIGTERM` to the daemon's process group on Unix so it can release CoreDevice/USB
/// sessions cleanly before [`end_tree`] escalates to `SIGKILL`.
#[cfg(unix)]
fn send_sigterm_tree(child: &Child) {
    if let Some(pgid) = child.id().and_then(|pid| libc::pid_t::try_from(pid).ok())
        && pgid > 1
    {
        // SAFETY: signals only the process group led by our unreaped child (`process_group(0)`).
        unsafe {
            libc::killpg(pgid, libc::SIGTERM);
        }
    }
}

fn spawn_daemon_stderr_drain(
    mut stderr: tokio::process::ChildStderr,
    ring: StderrRingBuffer,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            match stderr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => ring.push(&buf[..n]),
            }
        }
    })
}

/// Ends everything the daemon started, not only the daemon: the Windows job, and on Unix its
/// process group while tokio has not reaped the leader (`Child::id` is None once it has, and
/// then the group id may no longer be ours).
fn end_tree(child: &Child, tree: &goat2_engine_api::spawn_guard::ProcessTree) {
    // Windows ends the job alone: the child's id names no process group there.
    #[cfg(not(unix))]
    let _ = child;
    #[cfg(unix)]
    if let Some(pgid) = child.id().and_then(|pid| libc::pid_t::try_from(pid).ok())
        && pgid > 1
    {
        // SAFETY: signals only the group led by our unreaped child.
        unsafe {
            libc::killpg(pgid, libc::SIGKILL);
        }
    }
    tree.close();
}

#[derive(Default)]
struct DaemonState {
    running: Option<Running>,
    dir_created: bool,
    sealed: bool,
    last_failure: Option<(Instant, String)>,
    last_sidecar_activity: Option<Instant>,
}

/// Owns one `agent-iphone serve` child and its private runtime directory.
pub struct NativeDaemon {
    /// Bumped on every successful start: state the previous process held (or could still apply)
    /// cannot exist in a later generation.
    generation: std::sync::atomic::AtomicU64,
    /// True when shared across host-lifetime surfaces (`PhysicalIosService` + `Goat2PhoneEngine`).
    shared: std::sync::atomic::AtomicBool,
    /// Shared privacy curtain gate unifying `PhysicalIosService` and `Goat2PhoneEngine`.
    privacy_curtain: std::sync::Arc<goat2_phone::PrivacyCurtainGate>,
    /// The person's Phone Use guard choices; read for `serve` arguments at each start.
    guard_toggles: std::sync::Arc<goat2_phone::PhoneGuardToggles>,
    /// Bounded `32 KiB` `stderr` ring buffer capturing actionable daemon crash diagnostics.
    stderr_ring: StderrRingBuffer,
    config: DaemonConfig,
    run_dir: PathBuf,
    /// Keeps [Self::run_dir] hidden from agents behind the Vault fence.
    folder: Option<HostFolder>,
    socket_path: PathBuf,
    token_path: PathBuf,
    /// Rate limit of the unexpected-exit warning.
    exit_warnings: crate::device::warn_limit::WarnLimiter,
    state: Mutex<DaemonState>,
}

impl std::fmt::Debug for NativeDaemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeDaemon")
            .field("socket_path", &self.socket_path)
            .finish()
    }
}

fn unavailable(msg: impl Into<String>) -> PhysicalIosError {
    PhysicalIosError::SidecarUnavailable(msg.into())
}

/// A start failure that happened before any request reached a device, led by the
/// [`SidecarFailure`] marker so `screen.phone()` bind can name the reason (#5820).
fn sidecar_failed(failure: SidecarFailure, human: &str) -> PhysicalIosError {
    unavailable(format!("{}: {human}", failure.to_message()))
}

/// The phone transport error for a daemon start failure: a marked message passes through
/// unchanged (so the marker stays at its start), anything else keeps its display text.
pub(crate) fn start_failure_to_phone_error(err: PhysicalIosError) -> goat2_phone::PhoneError {
    match err {
        PhysicalIosError::SidecarUnavailable(msg) if SidecarFailure::parse(&msg).is_some() => {
            goat2_phone::PhoneError::Transport(msg)
        }
        other => goat2_phone::PhoneError::Transport(other.to_string()),
    }
}

impl NativeDaemon {
    pub fn new(config: DaemonConfig) -> Self {
        match reserve_runtime_dir() {
            Ok(folder) => {
                let mut daemon = Self::with_run_dir(config, folder.path().to_path_buf());
                daemon.folder = Some(folder);
                daemon
            }
            // Hidden from agents too. If it cannot be made either, the start says so.
            Err(error) => {
                tracing::warn!(%error, "agent-iphone gets its folder in the data folder");
                let run_dir = config.data_dir.join("cache/agent-iphone");
                Self::with_run_dir(config, run_dir)
            }
        }
    }

    pub fn for_data_dir(data_dir: PathBuf) -> Self {
        Self::new(DaemonConfig::for_data_dir(data_dir))
    }

    pub fn with_run_dir(config: DaemonConfig, run_dir: PathBuf) -> Self {
        Self {
            socket_path: run_dir.join("d.sock"),
            token_path: run_dir.join("ws.token"),
            generation: std::sync::atomic::AtomicU64::new(0),
            shared: std::sync::atomic::AtomicBool::new(false),
            privacy_curtain: std::sync::Arc::new(goat2_phone::PrivacyCurtainGate::new()),
            guard_toggles: std::sync::Arc::default(),
            stderr_ring: StderrRingBuffer::new(),
            run_dir,
            folder: None,
            config,
            exit_warnings: Default::default(),
            state: Mutex::new(DaemonState::default()),
        }
    }

    /// Marks this daemon as shared across host-lifetime surfaces so tearing down one
    /// `PhysicalIosService` (e.g. toggling Device Support off/on) stops the child without
    /// permanently sealing `NativeDaemon`, and idle reclamation respects `screen.phone()` activity.
    pub fn mark_shared(&self) {
        self.shared
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(crate) fn is_shared(&self) -> bool {
        self.shared.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn privacy_curtain(&self) -> std::sync::Arc<goat2_phone::PrivacyCurtainGate> {
        std::sync::Arc::clone(&self.privacy_curtain)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Returns the bounded `32 KiB` `stderr` tail captured from the supervised daemon.
    pub fn last_stderr_tail(&self) -> String {
        self.stderr_ring.snapshot()
    }

    /// One host log line for a daemon that ended on its own after it was ready. The exit code only:
    /// the daemon's output can name devices.
    fn note_unexpected_exit(&self, child: &mut Child) {
        if let Ok(Some(status)) = child.try_wait()
            && self.exit_warnings.admit("exited", "agent_iphone")
        {
            tracing::warn!(
                exit_code = crate::device::warn_limit::exit_code(status),
                "agent-iphone exited after startup"
            );
        }
    }

    /// The running daemon's endpoint, without starting one.
    pub(crate) async fn current(&self) -> Option<DaemonWsEndpoint> {
        let mut st = self.state.lock().await;
        let alive = st
            .running
            .as_mut()
            .is_some_and(|r| matches!(r.child.try_wait(), Ok(None)));
        if alive {
            return st.running.as_ref().map(|r| r.endpoint.clone());
        }
        if let Some(mut dead) = st.running.take() {
            self.note_unexpected_exit(&mut dead.child);
            end_tree(&dead.child, &dead.tree);
            dead.drain.abort();
            if let Some(sd) = dead.stderr_drain {
                sd.abort();
            }
            self.remove_runtime_files();
        }
        None
    }

    /// Returns the running daemon's endpoint, starting (and if needed provisioning) it first.
    pub(crate) async fn ensure_running(&self) -> Result<DaemonWsEndpoint, PhysicalIosError> {
        let mut st = self.state.lock().await;
        if st.sealed {
            return Err(unavailable("shutting down"));
        }
        if let Some(r) = st.running.as_mut() {
            let alive = matches!(r.child.try_wait(), Ok(None));
            if alive && r.serve_args == self.guard_toggles.serve_args() {
                return Ok(r.endpoint.clone());
            }
            match st.running.take() {
                // A guard the daemon reads at start changed: restart it.
                Some(old) if alive => Self::kill(old).await,
                Some(mut dead) => {
                    self.note_unexpected_exit(&mut dead.child);
                    end_tree(&dead.child, &dead.tree);
                    dead.drain.abort();
                    if let Some(sd) = dead.stderr_drain {
                        sd.abort();
                    }
                }
                None => {}
            }
            self.remove_runtime_files();
        }
        if let Some((at, msg)) = &st.last_failure
            && at.elapsed() < START_RETRY_BACKOFF
        {
            return Err(unavailable(msg.clone()));
        }
        match self.start(&mut st).await {
            Ok(running) => {
                let endpoint = running.endpoint.clone();
                st.running = Some(running);
                st.last_failure = None;
                self.generation
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                Ok(endpoint)
            }
            Err(err) => {
                let msg = match &err {
                    PhysicalIosError::SidecarUnavailable(m) => m.clone(),
                    other => other.to_string(),
                };
                st.last_failure = Some((Instant::now(), msg));
                Err(err)
            }
        }
    }

    /// Stops a running daemon (idle reclamation or Device Support off); the next call starts fresh.
    pub async fn stop(&self) {
        // Held across kill and unlink: a concurrent start must not get its fresh socket removed.
        let mut st = self.state.lock().await;
        if let Some(r) = st.running.take() {
            Self::kill(r).await;
        }
        st.last_sidecar_activity = None;
        self.remove_runtime_files();
    }

    /// Stops a shared daemon during idle reclamation only if `screen.phone()` has also been idle
    /// for at least `min_idle`. Returns `true` if stopped (or already stopped), `false` if skipped.
    pub(crate) async fn stop_if_sidecar_idle(&self, min_idle: Duration) -> bool {
        let mut st = self.state.lock().await;
        if st
            .last_sidecar_activity
            .is_some_and(|last| last.elapsed() < min_idle)
        {
            return false;
        }
        if let Some(r) = st.running.take() {
            Self::kill(r).await;
        }
        st.last_sidecar_activity = None;
        self.remove_runtime_files();
        true
    }

    /// Handles `NativeRustIosBackend::stop_sidecar`: owned daemons seal permanently on backend
    /// shutdown; host-shared daemons stop without sealing on backend shutdown (so toggling Device
    /// Support off -> on recovers cleanly) and skip idle reclamation while `screen.phone()` is
    /// actively using the daemon.
    pub(crate) async fn stop_from_backend(&self, backend_shutting_down: bool) -> bool {
        if !self.shared.load(std::sync::atomic::Ordering::Acquire) {
            if backend_shutting_down {
                self.shutdown().await;
            } else {
                self.stop().await;
            }
            return true;
        }
        if backend_shutting_down {
            self.stop().await;
            true
        } else {
            self.stop_if_sidecar_idle(SHARED_IDLE_GRACE).await
        }
    }

    async fn kill(mut r: Running) {
        // Graceful SIGTERM (1.5s grace) before escalating to SIGKILL + process-tree teardown.
        #[cfg(unix)]
        {
            send_sigterm_tree(&r.child);
            if tokio::time::timeout(GRACEFUL_SHUTDOWN_GRACE, r.child.wait())
                .await
                .is_ok()
            {
                r.tree.close();
                r.drain.abort();
                if let Some(sd) = r.stderr_drain {
                    sd.abort();
                }
                return;
            }
        }
        end_tree(&r.child, &r.tree);
        let _ = r.child.start_kill();
        let _ = tokio::time::timeout(SHUTDOWN_GRACE, r.child.wait()).await;
        r.drain.abort();
        if let Some(sd) = r.stderr_drain {
            sd.abort();
        }
    }

    /// Stops the daemon for good (later calls fail with `SidecarUnavailable`).
    pub async fn shutdown(&self) {
        let mut st = self.state.lock().await;
        st.sealed = true;
        self.privacy_curtain.set_global_curtain(true);
        if let Some(r) = st.running.take() {
            Self::kill(r).await;
        }
        self.remove_runtime_dir();
    }

    fn create_run_dir(&self, st: &mut DaemonState) -> Result<(), PhysicalIosError> {
        if st.dir_created {
            let meta = std::fs::symlink_metadata(&self.run_dir)
                .map_err(|e| unavailable(format!("agent-iphone runtime dir vanished: {e}")))?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(unavailable(
                    "agent-iphone runtime dir is not a private directory",
                ));
            }
            return Ok(());
        }
        if let Some(parent) = self.run_dir.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| unavailable(format!("create agent-iphone runtime parent dir: {e}")))?;
        }
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        // Non-recursive create: fails if anything already sits at the random path. A Vault fence may have made the folder
        // itself, because it can hide only what is there.
        let is_made = self.folder.is_some()
            && (self.run_dir.symlink_metadata()).is_ok_and(|meta| is_own_private_dir(&meta));
        if !is_made {
            builder
                .create(&self.run_dir)
                .map_err(|e| unavailable(format!("create agent-iphone runtime dir: {e}")))?;
        }
        st.dir_created = true;
        Ok(())
    }

    async fn resolve_executable(&self) -> Result<(PathBuf, Option<PathBuf>), PhysicalIosError> {
        if let Some(exe) = &self.config.executable_override {
            return Ok((exe.clone(), self.config.dex_path.clone()));
        }
        let platform = TargetPlatform::current().ok_or_else(|| {
            unavailable(format!(
                "agent-iphone has no release for {}/{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
        })?;
        let req = ProvisionRequest {
            data_dir: &self.config.data_dir,
            host_exe: self.config.host_exe.as_deref(),
            platform,
            auto_install: self.config.auto_install,
            dev_bin_override: dev_bin_override_from_env(),
            dev_dex_override: self
                .config
                .dex_path
                .clone()
                .or_else(dev_dex_override_from_env),
            archive_override: None,
        };
        let provisioned = provision_sidecar(&req).await.map_err(|e| {
            let hint = if self.config.auto_install {
                ""
            } else {
                " (download disabled by GOAT2_PHONE_AUTO_INSTALL)"
            };
            let human = format!("agent-iphone is not available: {e}{hint}");
            match e {
                // Not installed (or no pin): keep the generic install hint.
                ProvisionError::UnpinnedRelease { .. } | ProvisionError::NotProvisioned(_) => {
                    unavailable(human)
                }
                other => sidecar_failed(other.sidecar_failure(), &human),
            }
        })?;
        let dex = self.config.dex_path.clone().or(provisioned.dex_path);
        Ok((provisioned.executable, dex))
    }

    async fn start(&self, st: &mut DaemonState) -> Result<Running, PhysicalIosError> {
        self.create_run_dir(st)?;
        self.remove_runtime_files();
        let (exe, dex) = self.resolve_executable().await?;

        let exe = goat2_host_kit::fenced_start::unchangeable(&exe)
            .await
            .map_err(|error| unavailable(format!("agent-iphone is not available: {error}")))?;
        let mut std_cmd = std::process::Command::new(&exe);
        {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            std_cmd.no_console_window();
        }
        goat2_engine_api::process::scrub_host_runtime_env(&mut std_cmd);
        let adb_addr = goat2_phone::resolve_adb_server_addr();
        let serve_args = self.guard_toggles.serve_args();
        std_cmd.args(build_serve_args(
            &self.socket_path,
            &self.token_path,
            dex.as_deref(),
            adb_addr.as_deref(),
            &serve_args,
        ));
        let mut cmd = tokio::process::Command::from(std_cmd);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        self.stderr_ring.clear();
        let (mut child, tree) =
            goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut cmd, |cmd| {
                goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            })
            .map_err(|e| {
                sidecar_failed(
                    goat2_phone::sidecar_failure::classify_spawn_error(&e, &exe),
                    "failed to start agent-iphone",
                )
            })?;
        let mut stderr_drain = child
            .stderr
            .take()
            .map(|stderr| spawn_daemon_stderr_drain(stderr, self.stderr_ring.clone()));
        // On record before it is used; if it cannot be, it does not run (A9).
        let ready = match goat2_engine_api::owned_groups::register_child(&child) {
            Ok(group) => self
                .await_ready(&mut child, &mut stderr_drain)
                .await
                .map(|ready| (ready, group)),
            Err(e) => Err(unavailable(format!(
                "agent-iphone stopped: its process group could not be recorded for cleanup ({e})"
            ))),
        };
        match ready {
            Ok(((endpoint, drain), group)) => Ok(Running {
                child,
                tree,
                serve_args,
                endpoint,
                drain,
                stderr_drain,
                _group: group,
            }),
            Err(err) => {
                end_tree(&child, &tree);
                let _ = child.start_kill();
                let _ = tokio::time::timeout(SHUTDOWN_GRACE, child.wait()).await;
                if let Some(mut sd) = stderr_drain
                    && tokio::time::timeout(Duration::from_millis(100), &mut sd)
                        .await
                        .is_err()
                {
                    sd.abort();
                }
                let tail = self.stderr_ring.snapshot();
                if !tail.trim().is_empty() {
                    tracing::warn!(
                        target: "goat2_host_device::physical_ios::native_daemon",
                        stderr_tail = %tail.trim(),
                        "agent-iphone daemon failed before ready"
                    );
                }
                self.remove_runtime_files();
                Err(err)
            }
        }
    }

    async fn await_ready(
        &self,
        child: &mut Child,
        stderr_drain: &mut Option<tokio::task::JoinHandle<()>>,
    ) -> Result<(DaemonWsEndpoint, tokio::task::JoinHandle<()>), PhysicalIosError> {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| unavailable("agent-iphone stdout unavailable"))?;
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        let read = tokio::time::timeout(DAEMON_READY_TIMEOUT, async {
            (&mut reader)
                .take(MAX_READY_LINE_BYTES)
                .read_until(b'\n', &mut line)
                .await
        })
        .await;
        match read {
            Err(_) => {
                return Err(sidecar_failed(
                    SidecarFailure::new(SidecarFailureKind::Launch, "readiness_timed_out"),
                    "timed out waiting for agent-iphone to start",
                ));
            }
            Ok(Err(_)) => {
                return Err(sidecar_failed(
                    SidecarFailure::new(SidecarFailureKind::Launch, "readiness_read_failed"),
                    "could not read agent-iphone readiness",
                ));
            }
            Ok(Ok(0)) => {
                // stdout closed: reap the exiting child and drain stderr briefly so loader ABI
                // errors (e.g. missing GLIBC_2.39) are reported as `HostAbi` (#5820).
                let exit_status = tokio::time::timeout(Duration::from_millis(500), child.wait())
                    .await
                    .ok()
                    .and_then(Result::ok);
                if let Some(drain) = stderr_drain.as_mut()
                    && tokio::time::timeout(Duration::from_millis(100), drain)
                        .await
                        .is_ok()
                {
                    *stderr_drain = None;
                }
                let tail = self.stderr_ring.snapshot();
                let failure = match exit_status {
                    Some(status) => goat2_phone::classify_exit_before_ready(&tail, status.code()),
                    None => {
                        let classified = goat2_phone::sidecar_failure::classify_exit(&tail, None);
                        if classified.kind == SidecarFailureKind::HostAbi {
                            classified
                        } else {
                            SidecarFailure::new(SidecarFailureKind::Launch, "exited_before_ready")
                        }
                    }
                };
                return Err(sidecar_failed(
                    failure,
                    "agent-iphone exited before it was ready",
                ));
            }
            Ok(Ok(_)) if !line.ends_with(b"\n") => {
                return Err(unavailable("agent-iphone readiness line is malformed"));
            }
            Ok(Ok(_)) => {}
        }
        let addr = parse_ready_line(&line)?;
        let token = read_token_file(&self.token_path)?;
        verify_socket(&self.socket_path)?;
        // Keep reading stdout so the daemon never blocks on, or dies from, its pipe.
        let drain = tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            while let Ok(n) = reader.read(&mut buf).await {
                if n == 0 {
                    break;
                }
            }
        });
        Ok((DaemonWsEndpoint { addr, token }, drain))
    }

    fn remove_runtime_files(&self) {
        let mut lock_os = self.socket_path.as_os_str().to_os_string();
        lock_os.push(".lock");
        for path in [
            self.socket_path.clone(),
            PathBuf::from(lock_os),
            self.token_path.clone(),
        ] {
            if std::fs::symlink_metadata(&path).is_ok() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    fn remove_runtime_dir(&self) {
        if let Ok(meta) = std::fs::symlink_metadata(&self.run_dir)
            && meta.is_dir()
            && !meta.file_type().is_symlink()
        {
            let _ = std::fs::remove_dir_all(&self.run_dir);
        }
    }
}

impl Drop for NativeDaemon {
    fn drop(&mut self) {
        if let Some(mut r) = self.state.get_mut().running.take() {
            end_tree(&r.child, &r.tree);
            let _ = r.child.start_kill();
            r.drain.abort();
            if let Some(sd) = r.stderr_drain {
                sd.abort();
            }
            // Reap off the dropping thread when a runtime exists; kill_on_drop covers the rest.
            if !matches!(r.child.try_wait(), Ok(Some(_)))
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                let mut child = r.child;
                handle.spawn(async move {
                    let _ = tokio::time::timeout(SHUTDOWN_GRACE, child.wait()).await;
                });
            }
        }
        self.remove_runtime_dir();
    }
}

#[async_trait::async_trait]
impl goat2_phone::SidecarDaemonProvider for NativeDaemon {
    async fn ensure_socket(&self) -> Result<PathBuf, goat2_phone::PhoneError> {
        self.ensure_running()
            .await
            .map_err(start_failure_to_phone_error)?;
        self.state.lock().await.last_sidecar_activity = Some(Instant::now());
        Ok(self.socket_path().to_path_buf())
    }

    async fn is_running(&self) -> bool {
        self.current().await.is_some()
    }

    async fn shutdown(&self) {
        NativeDaemon::shutdown(self).await;
    }

    fn privacy_curtain(&self) -> Option<std::sync::Arc<goat2_phone::PrivacyCurtainGate>> {
        Some(NativeDaemon::privacy_curtain(self))
    }

    fn guard_toggles(&self) -> Option<std::sync::Arc<goat2_phone::PhoneGuardToggles>> {
        Some(std::sync::Arc::clone(&self.guard_toggles))
    }
}

impl super::native_backend::NativeRustIosBackend {
    /// Production backend sharing a host-owned [`NativeDaemon`] with `Goat2PhoneEngine` so
    /// `device.*` and `screen.phone()` never spawn competing `agent-iphone serve` processes.
    pub fn with_shared_daemon(daemon: std::sync::Arc<NativeDaemon>, data_dir: PathBuf) -> Self {
        daemon.mark_shared();
        let mut config = goat2_phone::Goat2PhoneConfig::default();
        config.privacy_curtain = Some(daemon.privacy_curtain());
        config.sidecar = goat2_phone::SidecarConfig {
            socket_path: Some(daemon.socket_path().to_path_buf()),
            attach_existing_socket: true,
            data_dir: Some(data_dir),
            guard_toggles: std::sync::Arc::clone(&daemon.guard_toggles),
            ..config.sidecar
        };
        Self::build(
            std::sync::Arc::new(goat2_phone::Goat2PhoneAdapter::new(config)),
            true,
            true,
            true,
            Some(super::native_backend::DaemonLink::Supervised(daemon)),
        )
    }
}

#[path = "native_daemon_args.rs"]
mod args;
pub(crate) use args::build_serve_args;

/// Parses `{"status":"ready","wsAddr":"127.0.0.1:<port>",...}`. The address must be numeric
/// loopback with a real port: the bearer token is only ever sent there.
pub(crate) fn parse_ready_line(line: &[u8]) -> Result<SocketAddr, PhysicalIosError> {
    let value: serde_json::Value = serde_json::from_slice(line)
        .map_err(|_| unavailable("agent-iphone readiness line is not JSON"))?;
    if value.get("status").and_then(serde_json::Value::as_str) != Some("ready") {
        return Err(unavailable("agent-iphone did not report ready"));
    }
    let addr: SocketAddr = value
        .get("wsAddr")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| unavailable("agent-iphone readiness has no numeric wsAddr"))?;
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err(unavailable("agent-iphone WebSocket is not on loopback"));
    }
    Ok(addr)
}

/// Reads the daemon's WebSocket token: a private regular non-symlink file holding one printable
/// ASCII token.
pub(crate) fn read_token_file(path: &Path) -> Result<String, PhysicalIosError> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| unavailable("agent-iphone did not write its WebSocket token"))?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_TOKEN_BYTES {
        return Err(unavailable(
            "agent-iphone WebSocket token file is not a private file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(unavailable("agent-iphone WebSocket token file is not 0600"));
        }
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|_| unavailable("agent-iphone WebSocket token is unreadable"))?;
    let token = raw.trim();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(unavailable("agent-iphone WebSocket token is malformed"));
    }
    Ok(token.to_owned())
}

fn verify_socket(path: &Path) -> Result<(), PhysicalIosError> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| unavailable("agent-iphone did not bind its socket"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if meta.file_type().is_symlink() || !meta.file_type().is_socket() {
            return Err(unavailable("agent-iphone socket path is not a socket"));
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    Ok(())
}

#[cfg(test)]
#[path = "native_daemon_lifecycle_tests.rs"]
mod lifecycle_tests;
