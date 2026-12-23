//! Supervised UDS NDJSON RPC client for the standalone `agent-iphone` sidecar binary.
//!
//! Security and lifecycle guarantees:
//! - Lazy child spawn (`agent-iphone serve --socket <uid-scoped-uds-path> [--dex-path <dex>]`)
//!   using `scrub_host_runtime_env`, `NoConsoleWindow`, `ProcessTree::spawn` (Windows
//!   kill-on-close Job Object), `owned_groups::register_child` (Unix `host.json` cleanup),
//!   and `spawn_locked`.
//! - Bounded `8 MiB` per-line framing limit rejecting oversized frames before unbounded allocation.
//! - Non-symlink check on socket & parent directory plus Unix `peer_cred()` UID verification.
//! - Graceful teardown on `shutdown()` and `Drop` (bounded terminate + reap, zero zombie children).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use goat2_engine_api::owned_groups::{OwnedGroup, register_child};
use goat2_engine_api::process::scrub_host_runtime_env;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree, spawn_locked};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::guards::PhoneGuardToggles;
use crate::protocol::{
    ActionEffect, BatchActionReceipt, BatchActionRequest, CommandReceipt, CommandTarget,
    DeviceDescriptor, LiveInputEvent, PhoneCommand, PhoneError,
};
use crate::provision::{
    ProvisionRequest, TargetPlatform, auto_install_enabled_from_env,
    auto_install_override_from_env, dev_bin_override_from_env, dev_dex_override_from_env,
    provision_sidecar,
};

mod control_rpc;
mod envelope;
#[cfg(all(test, unix))]
#[path = "sidecar_exit_tests.rs"]
mod exit_tests;
mod exit_warning;
mod ios_handle;
mod lifecycle;
mod secret_fill;
pub(crate) mod uds;
pub mod winpipe;
pub use envelope::{UdsError, UdsRequest, UdsResponse};
pub use ios_handle::PhysicalIosSidecarHandle;
pub use lifecycle::{GRACEFUL_SHUTDOWN_GRACE, SIDECAR_STDERR_RING_BYTES, StderrRingBuffer};
use lifecycle::{graceful_shutdown_child, kill_child_tree_now, spawn_stderr_drain};
pub(crate) use secret_fill::scrub_receipt_secret;
pub use secret_fill::{PrepareFillSecretResult, SidecarCapabilities};
pub use winpipe::{
    WIN32_ERROR_ACCESS_DENIED, WIN32_ERROR_ALREADY_EXISTS, WIN32_ERROR_FILE_NOT_FOUND,
    WIN32_ERROR_PIPE_BUSY, WINDOWS_PIPE_PREFIX, classify_windows_pipe_error,
    derive_windows_pipe_name, is_windows_pipe_busy,
};

pub(crate) use uds::UdsPeerIdentity;
#[cfg(all(test, unix))]
pub(crate) use uds::make_uid_scoped_socket_dir_in;
pub(crate) use uds::{SIDECAR_SOCKET_FILE, make_uid_scoped_socket_dir};
use uds::{
    map_fill_uds_error, map_observe_uds_error, map_uds_error, uds_roundtrip, wait_for_sidecar_ready,
};
pub use uds::{sanitize_launch_rejection_detail, sanitize_launch_rejection_reason};

/// Hard maximum byte size of a single NDJSON UDS RPC line (`8 MiB`).
pub const MAX_UDS_LINE_BYTES: usize = 8 * 1024 * 1024;

/// Default per-RPC timeout over the local sidecar UDS channel.
pub const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// Default per-RPC timeout floor for read-only `observe` calls over UDS, leaving headroom for
/// cold Android emulator DEX bootstrap, accessibility tree capture, and `dumpsys` brackets.
pub const OBSERVE_RPC_TIMEOUT: Duration = Duration::from_secs(45);

/// Selects the UDS timeout budget for read-only `observe` calls.
///
/// Applies the [`OBSERVE_RPC_TIMEOUT`] floor for default or longer configurations, while
/// preserving an explicitly shorter timeout (`< DEFAULT_RPC_TIMEOUT`) so tight caller budgets
/// and fast timeout unit tests are never slowed down.
pub(crate) fn observe_request_timeout(configured: Duration) -> Duration {
    if configured < DEFAULT_RPC_TIMEOUT {
        configured
    } else {
        configured.max(OBSERVE_RPC_TIMEOUT)
    }
}

/// Startup readiness timeout waiting for a lazily spawned sidecar to bind its UDS socket.
pub const SIDECAR_START_TIMEOUT: Duration = Duration::from_secs(10);

/// Shared lazy supervisor for a single `agent-iphone serve` daemon process.
///
/// Allows host subsystems (`PhysicalIosService` and `Goat2PhoneEngine`) to share one
/// supervised daemon socket and WebSocket endpoint instead of spawning competing children
/// against the same USB CoreDevice tunnel.
#[async_trait::async_trait]
pub trait SidecarDaemonProvider: Send + Sync + std::fmt::Debug {
    /// Ensures the shared daemon is running and returns its UDS socket path.
    async fn ensure_socket(&self) -> Result<PathBuf, PhoneError>;

    /// Returns `true` when the shared daemon child is currently alive (never spawns).
    async fn is_running(&self) -> bool;

    /// Gracefully stops and seals the shared daemon.
    async fn shutdown(&self);

    /// Optional host-shared [`crate::guards::PrivacyCurtainGate`] unifying `PhysicalIosService`
    /// and `Goat2PhoneEngine` curtain state on a single gate.
    fn privacy_curtain(&self) -> Option<Arc<crate::guards::PrivacyCurtainGate>> {
        None
    }

    /// Optional host-shared Phone Use guard toggles the daemon was started with.
    fn guard_toggles(&self) -> Option<Arc<PhoneGuardToggles>> {
        None
    }
}

/// Configuration for [`SidecarTransport`].
#[derive(Debug, Clone)]
pub struct SidecarConfig {
    /// Explicit UDS socket path. When `attach_existing_socket` is true, connects directly
    /// without spawning a child process (ideal for external daemons and integration tests).
    pub socket_path: Option<PathBuf>,
    pub attach_existing_socket: bool,
    /// Optional shared daemon supervisor used instead of spawning a private child.
    pub daemon_provider: Option<Arc<dyn SidecarDaemonProvider>>,
    pub data_dir: Option<PathBuf>,
    pub host_exe: Option<PathBuf>,
    pub dex_path: Option<PathBuf>,
    pub auto_install: bool,
    pub request_timeout: Duration,
    /// The person's Phone Use guard choices: read for `serve` arguments and applied to replies.
    pub guard_toggles: Arc<PhoneGuardToggles>,
}

impl Default for SidecarConfig {
    fn default() -> Self {
        Self {
            socket_path: None,
            attach_existing_socket: false,
            daemon_provider: None,
            data_dir: None,
            host_exe: std::env::current_exe().ok(),
            dex_path: None,
            auto_install: auto_install_enabled_from_env(),
            request_timeout: DEFAULT_RPC_TIMEOUT,
            guard_toggles: Arc::default(),
        }
    }
}

impl SidecarConfig {
    /// Builds a host-rooted configuration backed by `<data_dir>/tools/agent-iphone/...`.
    ///
    /// Enables SHA-256-verified HTTPS auto-install by default when no bundled binary exists,
    /// while honoring explicit `GOAT2_PHONE_AUTO_INSTALL=0` opt-out.
    pub fn for_data_dir(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: Some(data_dir.into()),
            auto_install: auto_install_override_from_env().unwrap_or(true),
            ..Self::default()
        }
    }

    /// Attaches directly to an already-listening UDS socket without spawning a child binary.
    pub fn attach_socket(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: Some(socket_path.into()),
            attach_existing_socket: true,
            ..Self::default()
        }
    }

    /// Delegates lazy daemon lifecycle to a shared [`SidecarDaemonProvider`].
    pub fn with_daemon_provider(provider: Arc<dyn SidecarDaemonProvider>) -> Self {
        Self {
            guard_toggles: provider.guard_toggles().unwrap_or_default(),
            daemon_provider: Some(provider),
            ..Self::default()
        }
    }
}

struct SpawnedSidecar {
    child: tokio::process::Child,
    /// Process tree owner (Windows kill-on-close Job Object; no-op on Unix).
    tree: ProcessTree,
    /// Guard arguments it was started with ([PhoneGuardToggles::serve_args]).
    serve_args: Vec<&'static str>,
    socket_path: PathBuf,
    owned_socket_dir: Option<PathBuf>,
    stderr_drain: Option<tokio::task::JoinHandle<()>>,
    /// Records the sidecar's process group in `host.json` while it runs on Unix (A9).
    _group: Option<OwnedGroup>,
}

/// Identity of the live sidecar daemon instance bound to cached capabilities.
/// Any change in generation, socket path, socket inode, or peer PID invalidates cached capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SidecarInstanceKey {
    pub daemon_generation: u64,
    pub socket_path: PathBuf,
    #[cfg(unix)]
    pub socket_dev: u64,
    #[cfg(unix)]
    pub socket_ino: u64,
    pub peer_pid: Option<i32>,
}

impl SidecarInstanceKey {
    pub(crate) fn peer_identity(&self) -> UdsPeerIdentity {
        UdsPeerIdentity {
            #[cfg(unix)]
            socket_dev: self.socket_dev,
            #[cfg(unix)]
            socket_ino: self.socket_ino,
            peer_pid: self.peer_pid,
        }
    }

    /// Returns `true` when `probe_peer` and `post` describe the exact same live daemon
    /// socket inode and peer PID as `self` (no replacement before, during, or after probe).
    pub(crate) fn matches_probe_and_post(&self, probe_peer: UdsPeerIdentity, post: &Self) -> bool {
        let pid_compatible = match (self.peer_pid, probe_peer.peer_pid, post.peer_pid) {
            (None, a, b) => a == b,
            (Some(pre), a, b) => Some(pre) == a && a == b,
        };
        #[cfg(unix)]
        let inode_match = self.socket_dev == probe_peer.socket_dev
            && probe_peer.socket_dev == post.socket_dev
            && self.socket_ino == probe_peer.socket_ino
            && probe_peer.socket_ino == post.socket_ino;
        #[cfg(not(unix))]
        let inode_match = true;
        self.socket_path == post.socket_path && inode_match && pid_compatible
    }
}

#[derive(Default)]
struct PeerState {
    identity: Option<UdsPeerIdentity>,
    hevc_support: HashMap<String, bool>,
    developer_mode: HashMap<String, bool>,
}

/// Supervised UDS NDJSON RPC transport to the standalone `agent-iphone` sidecar binary.
pub struct SidecarTransport {
    config: SidecarConfig,
    spawned: Mutex<Option<SpawnedSidecar>>,
    next_id: AtomicU64,
    daemon_generation: AtomicU64,
    peer: StdMutex<PeerState>,
    stderr_ring: StderrRingBuffer,
    exit_warning: exit_warning::ExitWarning,
}

impl std::fmt::Debug for SidecarTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SidecarTransport")
            .field(
                "attach_existing_socket",
                &self.config.attach_existing_socket,
            )
            .field("socket_path", &self.config.socket_path)
            .finish()
    }
}

impl Drop for SidecarTransport {
    fn drop(&mut self) {
        self.daemon_generation.fetch_add(1, Ordering::SeqCst);
        if let Some(mut s) = self.spawned.get_mut().take() {
            if let Some(drain) = s.stderr_drain.take() {
                drain.abort();
            }
            kill_child_tree_now(&mut s.child, &s.tree);
            let _ = s.child.try_wait();
            cleanup_owned_socket(&s.socket_path, s.owned_socket_dir.as_deref());
        }
    }
}

fn cleanup_owned_socket(socket_path: &Path, owned_dir: Option<&Path>) {
    if let Ok(meta) = std::fs::symlink_metadata(socket_path)
        && !meta.file_type().is_symlink()
    {
        let _ = std::fs::remove_file(socket_path);
    }
    let mut lock_os = socket_path.as_os_str().to_os_string();
    lock_os.push(".lock");
    let lock_path = PathBuf::from(lock_os);
    if let Ok(meta) = std::fs::symlink_metadata(&lock_path)
        && !meta.file_type().is_symlink()
    {
        let _ = std::fs::remove_file(&lock_path);
    }
    if let Some(dir) = owned_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
}

impl SidecarTransport {
    pub fn new(config: SidecarConfig) -> Self {
        Self {
            config,
            spawned: Mutex::new(None),
            next_id: AtomicU64::new(1),
            daemon_generation: AtomicU64::new(1),
            peer: StdMutex::default(),
            stderr_ring: StderrRingBuffer::new(),
            exit_warning: Default::default(),
        }
    }

    /// Returns the bounded `32 KiB` `stderr` tail captured from the latest spawned sidecar
    /// process for crash diagnostics.
    pub fn last_stderr_tail(&self) -> String {
        self.stderr_ring.snapshot()
    }

    /// The person's Phone Use guard choices this transport and its sidecar follow.
    pub fn guard_toggles(&self) -> Arc<PhoneGuardToggles> {
        Arc::clone(&self.config.guard_toggles)
    }

    fn peer_state(&self) -> std::sync::MutexGuard<'_, PeerState> {
        self.peer.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Advances whenever the daemon behind the socket stops, restarts or changes.
    pub(crate) fn daemon_generation(&self) -> u64 {
        self.daemon_generation.load(Ordering::SeqCst)
    }

    fn bump_daemon_generation(&self) {
        let mut peer = self.peer_state();
        *peer = PeerState::default();
        self.daemon_generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Returns the current live sidecar instance key (generation + socket path/inode + peer PID).
    pub(crate) async fn instance_key(&self) -> Result<SidecarInstanceKey, PhoneError> {
        let socket_path = self.ensure_socket().await?;
        #[cfg(unix)]
        let (socket_dev, socket_ino) = {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(&socket_path)
                .map_err(|e| PhoneError::Transport(format!("stat UDS socket: {e}")))?;
            (meta.dev(), meta.ino())
        };
        let peer_pid = {
            let last = self.peer_state().identity;
            match last {
                #[cfg(unix)]
                Some(id) if id.socket_dev == socket_dev && id.socket_ino == socket_ino => {
                    id.peer_pid
                }
                #[cfg(not(unix))]
                Some(id) => id.peer_pid,
                _ => None,
            }
        };
        let daemon_generation = self.daemon_generation.load(Ordering::SeqCst);
        Ok(SidecarInstanceKey {
            daemon_generation,
            socket_path,
            #[cfg(unix)]
            socket_dev,
            #[cfg(unix)]
            socket_ino,
            peer_pid,
        })
    }

    pub fn with_socket(socket_path: impl Into<PathBuf>) -> Self {
        Self::new(SidecarConfig::attach_socket(socket_path))
    }

    pub fn is_attached_socket(&self) -> bool {
        self.config.attach_existing_socket && self.config.socket_path.is_some()
    }

    /// Returns `true` when a lazily spawned or shared supervised sidecar child is currently alive.
    pub async fn has_running_child(&self) -> bool {
        if let Some(provider) = &self.config.daemon_provider {
            return provider.is_running().await;
        }
        let mut guard = self.spawned.lock().await;
        if let Some(existing) = guard.as_mut() {
            matches!(existing.child.try_wait(), Ok(None))
        } else {
            false
        }
    }

    /// Gracefully stops any lazily spawned `agent-iphone` sidecar child (`SIGTERM` with `1.5s`
    /// grace before `SIGKILL` on Unix) and reaps it cleanly.
    pub async fn shutdown(&self) {
        self.bump_daemon_generation();
        if let Some(provider) = &self.config.daemon_provider {
            provider.shutdown().await;
            return;
        }
        let spawned = {
            let mut guard = self.spawned.lock().await;
            guard.take()
        };
        let Some(mut s) = spawned else {
            return;
        };
        graceful_shutdown_child(&mut s.child, &s.tree).await;
        if let Some(drain) = s.stderr_drain.take() {
            drain.abort();
        }
        cleanup_owned_socket(&s.socket_path, s.owned_socket_dir.as_deref());
    }

    fn alloc_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    async fn ensure_socket(&self) -> Result<PathBuf, PhoneError> {
        if let Some(provider) = &self.config.daemon_provider {
            return provider.ensure_socket().await;
        }
        if self.config.attach_existing_socket {
            return self.config.socket_path.clone().ok_or_else(|| {
                PhoneError::InvalidArgument(
                    "attach_existing_socket requires socket_path".to_owned(),
                )
            });
        }

        let mut guard = self.spawned.lock().await;
        if let Some(existing) = guard.as_mut() {
            match existing.child.try_wait() {
                Ok(None) if existing.serve_args == self.config.guard_toggles.serve_args() => {
                    return Ok(existing.socket_path.clone());
                }
                status => {
                    if let Ok(Some(exit)) = status {
                        self.exit_warning.note(exit);
                    }
                    self.bump_daemon_generation();
                    if let Some(mut dead) = guard.take() {
                        if matches!(status, Ok(None)) {
                            // A guard the sidecar reads at start changed: restart it.
                            graceful_shutdown_child(&mut dead.child, &dead.tree).await;
                        }
                        if let Some(drain) = dead.stderr_drain.take() {
                            drain.abort();
                        }
                        dead.tree.close();
                        cleanup_owned_socket(&dead.socket_path, dead.owned_socket_dir.as_deref());
                    }
                }
            }
        }

        let platform = TargetPlatform::current().ok_or_else(|| {
            PhoneError::Unimplemented(format!(
                "unsupported platform for agent-iphone sidecar: {}/{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
        })?;
        let data_dir = self
            .config
            .data_dir
            .clone()
            .unwrap_or_else(default_data_dir);
        let req = ProvisionRequest {
            data_dir: &data_dir,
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
        let provisioned = provision_sidecar(&req).await.map_err(PhoneError::from)?;

        let (socket_path, owned_socket_dir) = if let Some(explicit) = &self.config.socket_path {
            (explicit.clone(), None)
        } else {
            let dir = make_uid_scoped_socket_dir()?;
            let sock = dir.join(SIDECAR_SOCKET_FILE);
            (sock, Some(dir))
        };

        let mut std_cmd = std::process::Command::new(&provisioned.executable);
        std_cmd.no_console_window();
        scrub_host_runtime_env(&mut std_cmd);
        let mut cmd = tokio::process::Command::from(std_cmd);
        NoConsoleWindow::no_console_window(&mut cmd);
        cmd.arg("serve").arg("--socket").arg(&socket_path);
        if let Some(dex) = self
            .config
            .dex_path
            .as_deref()
            .or(provisioned.dex_path.as_deref())
        {
            cmd.arg("--dex-path").arg(dex);
        }
        if let Some(adb_addr) = crate::adb_addr::resolve_adb_server_addr() {
            cmd.arg("--adb-addr").arg(adb_addr);
        }
        let serve_args = self.config.guard_toggles.serve_args();
        cmd.args(&serve_args);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);

        self.stderr_ring.clear();
        let (mut child, tree) = ProcessTree::spawn(&mut cmd, |cmd| spawn_locked(|| cmd.spawn()))
            .map_err(|err| {
                cleanup_owned_socket(&socket_path, owned_socket_dir.as_deref());
                crate::sidecar_failure::classify_spawn_error(&err, &provisioned.executable)
                    .into_phone_error()
            })?;

        let mut stderr_drain = child
            .stderr
            .take()
            .map(|stderr| spawn_stderr_drain(stderr, self.stderr_ring.clone()));

        // Record the child's process group in `host.json` while it runs on Unix (A9): its stdin is
        // null and it leads its own group, so if the host is SIGKILLed the desktop app or next host
        // start needs the group on record. Off Unix `register_child` returns `Ok(None)` and the
        // Windows kill-on-close Job Object in `tree` terminates the whole process tree directly.
        let group = match register_child(&child) {
            Ok(group) => group,
            Err(err) => {
                tracing::warn!(
                    target: "goat2_phone::sidecar",
                    error = %err,
                    "agent-iphone sidecar stopped: its process group could not be recorded for cleanup"
                );
                graceful_shutdown_child(&mut child, &tree).await;
                if let Some(mut drain) = stderr_drain
                    && tokio::time::timeout(Duration::from_millis(100), &mut drain)
                        .await
                        .is_err()
                {
                    drain.abort();
                }
                cleanup_owned_socket(&socket_path, owned_socket_dir.as_deref());
                return Err(crate::sidecar_failure::SidecarFailure::new(
                    crate::sidecar_failure::SidecarFailureKind::Launch,
                    "owned_group_unrecorded",
                )
                .into_phone_error());
            }
        };

        // Wait for the sidecar to emit its readiness line or bind its UDS socket.
        let ready = wait_for_sidecar_ready(
            &mut child,
            &socket_path,
            &mut stderr_drain,
            &self.stderr_ring,
        )
        .await;
        if let Err(err) = ready {
            graceful_shutdown_child(&mut child, &tree).await;
            drop(group);
            if let Some(mut drain) = stderr_drain
                && tokio::time::timeout(Duration::from_millis(100), &mut drain)
                    .await
                    .is_err()
            {
                drain.abort();
            }
            let tail = self.stderr_ring.snapshot();
            if !tail.trim().is_empty() {
                tracing::warn!(
                    target: "goat2_phone::sidecar",
                    stderr_tail = %tail.trim(),
                    "agent-iphone sidecar exited before ready"
                );
            }
            cleanup_owned_socket(&socket_path, owned_socket_dir.as_deref());
            return Err(err);
        }

        self.bump_daemon_generation();
        *guard = Some(SpawnedSidecar {
            child,
            tree,
            serve_args,
            socket_path: socket_path.clone(),
            owned_socket_dir,
            stderr_drain,
            _group: group,
        });
        Ok(socket_path)
    }

    /// Sends one NDJSON RPC request over the sidecar UDS socket with an explicit timeout budget,
    /// optionally verifying `expected_peer` on the connected socket BEFORE writing a single byte.
    async fn call_raw_bound_with_timeout(
        &self,
        method: &str,
        params: Value,
        expected_peer: Option<UdsPeerIdentity>,
        timeout: Duration,
    ) -> Result<(UdsResponse, UdsPeerIdentity), PhoneError> {
        let socket_path = self.ensure_socket().await?;
        let req = UdsRequest::new(self.alloc_id(), method, params);
        match uds_roundtrip(&socket_path, &req, timeout, expected_peer).await {
            Ok((mut resp, peer_id)) => {
                let toggles = &self.config.guard_toggles;
                if toggles.reply_skips_curtain(resp.result.as_ref()) {
                    self.bump_daemon_generation();
                    return Err(PhoneError::Transport(
                        "agent-iphone left a FLAG_SECURE screen uncurtained after the curtain was \
                         turned on; it restarts with the curtain on the next call"
                            .to_owned(),
                    ));
                }
                toggles.relax_sidecar_result(resp.result.as_mut());
                let mut peer = self.peer_state();
                if peer
                    .identity
                    .replace(peer_id)
                    .is_some_and(|prev| prev != peer_id)
                {
                    peer.hevc_support.clear();
                    peer.developer_mode.clear();
                    self.daemon_generation.fetch_add(1, Ordering::SeqCst);
                }
                Ok((resp, peer_id))
            }
            Err(err) => {
                if matches!(err, PhoneError::Transport(_))
                    || (expected_peer.is_some() && matches!(err, PhoneError::ControlLocked(_)))
                {
                    self.bump_daemon_generation();
                }
                Err(err)
            }
        }
    }

    /// Sends one NDJSON RPC request over the sidecar UDS socket, optionally verifying
    /// `expected_peer` on the connected socket BEFORE writing a single byte.
    pub(super) async fn call_raw_bound(
        &self,
        method: &str,
        params: Value,
        expected_peer: Option<UdsPeerIdentity>,
    ) -> Result<(UdsResponse, UdsPeerIdentity), PhoneError> {
        self.call_raw_bound_with_timeout(method, params, expected_peer, self.config.request_timeout)
            .await
    }

    /// Sends one NDJSON RPC request over the sidecar UDS socket and returns both the parsed
    /// envelope and the observed socket peer identity.
    pub(super) async fn call_raw_with_identity(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(UdsResponse, UdsPeerIdentity), PhoneError> {
        self.call_raw_bound(method, params, None).await
    }

    /// Sends one NDJSON RPC request over the sidecar UDS socket and returns the parsed envelope.
    pub async fn call_raw(&self, method: &str, params: Value) -> Result<UdsResponse, PhoneError> {
        self.call_raw_bound(method, params, None)
            .await
            .map(|(resp, _)| resp)
    }

    pub(super) async fn call_result(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Value, PhoneError> {
        self.call_result_mapped(method, params, None, map_uds_error)
            .await
    }

    pub(super) async fn call_result_bound(
        &self,
        method: &str,
        params: Value,
        expected_peer: Option<UdsPeerIdentity>,
    ) -> Result<Value, PhoneError> {
        self.call_result_mapped(method, params, expected_peer, map_uds_error)
            .await
    }

    /// [Self::call_result] for a secret-fill RPC: the fill's own refusals keep their codes.
    pub(super) async fn call_fill_result_bound(
        &self,
        method: &str,
        params: Value,
        expected_peer: Option<UdsPeerIdentity>,
    ) -> Result<Value, PhoneError> {
        self.call_result_mapped(method, params, expected_peer, map_fill_uds_error)
            .await
    }

    async fn call_result_mapped(
        &self,
        method: &str,
        params: Value,
        expected_peer: Option<UdsPeerIdentity>,
        map_error: fn(Option<UdsError>) -> PhoneError,
    ) -> Result<Value, PhoneError> {
        let (resp, _) = self.call_raw_bound(method, params, expected_peer).await?;
        if resp.ok {
            Ok(resp.result.unwrap_or(Value::Null))
        } else {
            Err(map_error(resp.error))
        }
    }

    pub(super) async fn call_with_fallback(
        &self,
        primary_method: &str,
        primary_params: Value,
        fallback_method: &str,
        fallback_params: Value,
    ) -> Result<Value, PhoneError> {
        self.call_with_fallback_peer(
            primary_method,
            primary_params,
            fallback_method,
            fallback_params,
        )
        .await
        .map(|(value, _)| value)
    }

    async fn call_with_fallback_peer(
        &self,
        primary_method: &str,
        primary_params: Value,
        fallback_method: &str,
        fallback_params: Value,
    ) -> Result<(Value, UdsPeerIdentity), PhoneError> {
        let (mut resp, mut peer) = self
            .call_raw_with_identity(primary_method, primary_params)
            .await?;
        if !resp.ok
            && resp
                .error
                .as_ref()
                .is_some_and(|e| e.code == "method_not_found")
        {
            (resp, peer) = self
                .call_raw_with_identity(fallback_method, fallback_params)
                .await?;
        }
        if resp.ok {
            Ok((resp.result.unwrap_or(Value::Null), peer))
        } else {
            Err(map_uds_error(resp.error))
        }
    }

    pub(crate) fn cached_hevc_support(&self, device_id: &str) -> Option<bool> {
        self.peer_state().hevc_support.get(device_id).copied()
    }

    pub(crate) fn cached_developer_mode(&self, device_id: &str) -> Option<bool> {
        self.peer_state().developer_mode.get(device_id).copied()
    }

    async fn device_list(
        &self,
        label: &str,
        fallback: &str,
    ) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        let result = self
            .call_with_fallback_peer(label, json!({}), fallback, json!({}))
            .await;
        let mut peer = self.peer_state();
        let (val, identity) = result.inspect_err(|_| {
            peer.hevc_support.clear();
            peer.developer_mode.clear();
        })?;
        if peer.identity != Some(identity) {
            return Err(PhoneError::Transport(
                "sidecar changed during discovery".into(),
            ));
        }
        // Replace the entire snapshot, including on malformed or empty replies.
        peer.hevc_support.clear();
        peer.developer_mode.clear();
        let (rows, label) = match val.get("devices") {
            Some(devices) => (devices, "devices field".to_owned()),
            None if val.is_array() => (&val, format!("{label} response")),
            None => return Ok(Vec::new()),
        };
        let devices: Vec<DeviceDescriptor> = serde_json::from_value(rows.clone())
            .map_err(|e| PhoneError::Transport(format!("invalid {label}: {e}")))?;
        // Keep optional stream and Developer Mode evidence outside the shared descriptor wire format.
        for (device, row) in devices.iter().zip(rows.as_array().into_iter().flatten()) {
            if let Some(value) = row
                .get("supportsHevcStream")
                .or_else(|| row.get("supports_hevc_stream"))
                .and_then(Value::as_bool)
            {
                peer.hevc_support.insert(device.device_id.clone(), value);
            }
            if let Some(dev_mode) = crate::ios_diagnostics::parse_developer_mode_value(row) {
                peer.developer_mode
                    .insert(device.device_id.clone(), dev_mode);
            }
        }
        Ok(devices)
    }

    pub async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        self.device_list("list_devices", "describe").await
    }

    pub async fn refresh_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        self.device_list("refresh_devices", "list_devices").await
    }

    pub async fn describe(&self, device_id: Option<&str>) -> Result<Value, PhoneError> {
        let params = match device_id {
            Some(id) => json!({ "deviceId": id }),
            None => json!({}),
        };
        self.call_with_fallback("status", params.clone(), "describe", params)
            .await
    }

    pub async fn status(&self) -> Result<Value, PhoneError> {
        self.call_with_fallback("status", json!({}), "ping", json!({}))
            .await
    }

    pub async fn observe(&self, target: &CommandTarget) -> Result<CommandReceipt, PhoneError> {
        self.observe_with_image(target, false).await
    }

    /// Captures a background observation probe (`background: true`) for internal foreground
    /// verification without minting an interactive snapshot or evicting the caller's `snapshotId`.
    pub async fn observe_background(
        &self,
        target: &CommandTarget,
    ) -> Result<CommandReceipt, PhoneError> {
        self.observe_background_with_identity(target)
            .await
            .map(|(receipt, _)| receipt)
    }

    /// Like [`Self::observe_background`], also returning the connected peer socket identity that
    /// answered the probe so subsequent mutations can bind dispatch to that exact daemon instance.
    pub(crate) async fn observe_background_with_identity(
        &self,
        target: &CommandTarget,
    ) -> Result<(CommandReceipt, UdsPeerIdentity), PhoneError> {
        let mut params = target_params(target);
        if let Some(map) = params.as_object_mut() {
            map.insert("background".to_owned(), Value::Bool(true));
        }
        let timeout = observe_request_timeout(self.config.request_timeout);
        let (resp, peer_id) = self
            .call_raw_bound_with_timeout("observe", params, None, timeout)
            .await?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else {
            return Err(map_observe_uds_error(resp.error));
        };
        let receipt = serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid observe receipt: {e}")))?;
        Ok((receipt, peer_id))
    }

    pub async fn observe_with_image(
        &self,
        target: &CommandTarget,
        include_image: bool,
    ) -> Result<CommandReceipt, PhoneError> {
        let mut params = target_params(target);
        if include_image && let Some(map) = params.as_object_mut() {
            map.insert("includeImage".to_owned(), Value::Bool(true));
            map.insert("includeScreenshot".to_owned(), Value::Bool(true));
        }
        let timeout = observe_request_timeout(self.config.request_timeout);
        let (resp, _) = self
            .call_raw_bound_with_timeout("observe", params, None, timeout)
            .await?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else {
            return Err(map_observe_uds_error(resp.error));
        };
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid observe receipt: {e}")))
    }

    pub async fn act(
        &self,
        target: &CommandTarget,
        command: &PhoneCommand,
    ) -> Result<CommandReceipt, PhoneError> {
        let mut params = target_params(target);
        if let Some(map) = params.as_object_mut() {
            map.insert(
                "command".to_owned(),
                serde_json::to_value(command).map_err(|e| {
                    PhoneError::InvalidArgument(format!("serialize phone command: {e}"))
                })?,
            );
        }
        let val = self.call_result("act", params).await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid act receipt: {e}")))
    }

    pub async fn batch(
        &self,
        target: &CommandTarget,
        batch: &BatchActionRequest,
    ) -> Result<BatchActionReceipt, PhoneError> {
        let mut params = target_params(target);
        if let Some(map) = params.as_object_mut() {
            map.insert(
                "batch".to_owned(),
                serde_json::to_value(batch).map_err(|e| {
                    PhoneError::InvalidArgument(format!("serialize batch request: {e}"))
                })?,
            );
        }
        let val = self.call_result("batch", params).await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid batch receipt: {e}")))
    }

    pub async fn live_input(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: &LiveInputEvent,
    ) -> Result<ActionEffect, PhoneError> {
        let params = json!({
            "deviceId": device_id,
            "controlEpoch": control_epoch,
            "event": event,
        });
        let val = self.call_result("live_input", params).await?;
        if let Some(eff) = val.get("effect") {
            serde_json::from_value(eff.clone())
                .map_err(|e| PhoneError::Transport(format!("invalid live_input effect: {e}")))
        } else {
            serde_json::from_value(val)
                .map_err(|e| PhoneError::Transport(format!("invalid live_input response: {e}")))
        }
    }
}

fn target_params(target: &CommandTarget) -> Value {
    let mut map = serde_json::Map::new();
    map.insert(
        "deviceId".to_owned(),
        Value::String(target.device_id.clone()),
    );
    if let Some(epoch) = target.control_epoch {
        map.insert("controlEpoch".to_owned(), json!(epoch));
    }
    if let Some(ref cid) = target.command_id {
        map.insert("commandId".to_owned(), Value::String(cid.clone()));
    }
    if let Some(ref pin) = target.device_pin {
        map.insert("devicePin".to_owned(), Value::String(pin.clone()));
    }
    Value::Object(map)
}

fn default_data_dir() -> PathBuf {
    if let Some(dir) = goat2_engine_api::home::data_dir_env() {
        return PathBuf::from(dir);
    }
    if let Some(home) = goat2_engine_api::home::host_home() {
        return home.join(".goat2");
    }
    std::env::temp_dir().join("goat2")
}
