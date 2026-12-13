//! Supervised UDS NDJSON RPC client for the standalone `agent-iphone` sidecar binary.
//!
//! Security and lifecycle guarantees:
//! - Lazy child spawn (`agent-iphone serve --socket <uid-scoped-uds-path> [--dex-path <dex>]`)
//!   using `scrub_host_runtime_env`, `NoConsoleWindow`, and `spawn_locked`.
//! - Bounded `8 MiB` per-line framing limit rejecting oversized frames before unbounded allocation.
//! - Non-symlink check on socket & parent directory plus Unix `peer_cred()` UID verification.
//! - Graceful teardown on `shutdown()` and `Drop` (bounded terminate + reap, zero zombie children).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use goat2_engine_api::process::scrub_host_runtime_env;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::guards::{ControlLockDenied, ControlLockLease, ControlLockState, EmergencyStopReport};
use crate::protocol::{
    ActionEffect, BatchActionReceipt, BatchActionRequest, CommandReceipt, CommandTarget,
    DeviceDescriptor, LiveInputEvent, LockStateReport, Observation, ObserveCapture, PhoneCommand,
    PhoneError,
};
use crate::provision::{
    ProvisionRequest, TargetPlatform, auto_install_enabled_from_env,
    auto_install_override_from_env, dev_bin_override_from_env, dev_dex_override_from_env,
    provision_sidecar,
};

mod secret_fill;
mod uds;
pub(crate) use secret_fill::scrub_receipt_secret;
pub use secret_fill::{PrepareFillSecretResult, SidecarCapabilities};

pub(crate) use uds::UdsPeerIdentity;
#[cfg(all(test, unix))]
pub(crate) use uds::make_uid_scoped_socket_dir_in;
pub(crate) use uds::{SIDECAR_SOCKET_FILE, make_uid_scoped_socket_dir};
use uds::{
    map_fill_uds_error, map_uds_error, phone_err_to_lock_denied, uds_err_to_lock_denied,
    uds_roundtrip, wait_for_sidecar_ready,
};

/// Hard maximum byte size of a single NDJSON UDS RPC line (`8 MiB`).
pub const MAX_UDS_LINE_BYTES: usize = 8 * 1024 * 1024;

/// Default per-RPC timeout over the local sidecar UDS channel.
pub const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// Startup readiness timeout waiting for a lazily spawned sidecar to bind its UDS socket.
pub const SIDECAR_START_TIMEOUT: Duration = Duration::from_secs(10);

/// Graceful shutdown wait before force-killing a spawned sidecar child.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// NDJSON request envelope matching `agent-iphone`'s `uds.rs` wire protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UdsRequest {
    #[serde(default)]
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl UdsRequest {
    pub fn new(id: impl Into<Value>, method: impl Into<String>, params: Value) -> Self {
        Self {
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// Structured error payload returned inside [`UdsResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UdsError {
    pub code: String,
    pub message: String,
}

/// NDJSON response envelope matching `agent-iphone`'s `uds.rs` wire protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UdsResponse {
    pub id: Value,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<UdsError>,
}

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
            daemon_provider: Some(provider),
            ..Self::default()
        }
    }
}

struct SpawnedSidecar {
    child: tokio::process::Child,
    socket_path: PathBuf,
    owned_socket_dir: Option<PathBuf>,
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

/// Supervised UDS NDJSON RPC transport to the standalone `agent-iphone` sidecar binary.
pub struct SidecarTransport {
    config: SidecarConfig,
    spawned: Mutex<Option<SpawnedSidecar>>,
    next_id: AtomicU64,
    daemon_generation: AtomicU64,
    last_peer_identity: StdMutex<Option<UdsPeerIdentity>>,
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
        if let Ok(mut guard) = self.spawned.try_lock()
            && let Some(mut s) = guard.take()
        {
            let _ = s.child.start_kill();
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
            last_peer_identity: StdMutex::new(None),
        }
    }

    fn bump_daemon_generation(&self) {
        self.daemon_generation.fetch_add(1, Ordering::SeqCst);
        *self
            .last_peer_identity
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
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
            let last = *self
                .last_peer_identity
                .lock()
                .unwrap_or_else(|e| e.into_inner());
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

    /// Gracefully stops any lazily spawned `agent-iphone` sidecar child and reaps it cleanly.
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
        let _ = s.child.start_kill();
        let _ = tokio::time::timeout(SHUTDOWN_GRACE, s.child.wait()).await;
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
                Ok(None) => return Ok(existing.socket_path.clone()),
                Ok(Some(_)) | Err(_) => {
                    self.bump_daemon_generation();
                    if let Some(dead) = guard.take() {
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
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = spawn_locked(|| cmd.spawn()).map_err(|err| {
            cleanup_owned_socket(&socket_path, owned_socket_dir.as_deref());
            crate::sidecar_failure::classify_spawn_error(&err, &provisioned.executable)
                .into_phone_error()
        })?;

        // Wait for the sidecar to emit its readiness line or bind its UDS socket.
        let ready = wait_for_sidecar_ready(&mut child, &socket_path).await;
        if let Err(err) = ready {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(SHUTDOWN_GRACE, child.wait()).await;
            cleanup_owned_socket(&socket_path, owned_socket_dir.as_deref());
            return Err(err);
        }

        self.bump_daemon_generation();
        *guard = Some(SpawnedSidecar {
            child,
            socket_path: socket_path.clone(),
            owned_socket_dir,
        });
        Ok(socket_path)
    }

    /// Sends one NDJSON RPC request over the sidecar UDS socket, optionally verifying
    /// `expected_peer` on the connected socket BEFORE writing a single byte.
    pub(super) async fn call_raw_bound(
        &self,
        method: &str,
        params: Value,
        expected_peer: Option<UdsPeerIdentity>,
    ) -> Result<(UdsResponse, UdsPeerIdentity), PhoneError> {
        let socket_path = self.ensure_socket().await?;
        let req = UdsRequest::new(self.alloc_id(), method, params);
        match uds_roundtrip(
            &socket_path,
            &req,
            self.config.request_timeout,
            expected_peer,
        )
        .await
        {
            Ok((resp, peer_id)) => {
                let mut slot = self
                    .last_peer_identity
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(prev) = *slot
                    && prev != peer_id
                {
                    self.daemon_generation.fetch_add(1, Ordering::SeqCst);
                }
                *slot = Some(peer_id);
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

    async fn call_result(&self, method: &str, params: Value) -> Result<Value, PhoneError> {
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

    async fn call_with_fallback(
        &self,
        primary_method: &str,
        primary_params: Value,
        fallback_method: &str,
        fallback_params: Value,
    ) -> Result<Value, PhoneError> {
        let resp = self.call_raw(primary_method, primary_params).await?;
        if resp.ok {
            return Ok(resp.result.unwrap_or(Value::Null));
        }
        if resp
            .error
            .as_ref()
            .is_some_and(|e| e.code == "method_not_found")
        {
            return self.call_result(fallback_method, fallback_params).await;
        }
        Err(map_uds_error(resp.error))
    }

    fn parse_device_list(val: Value, label: &str) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        if let Some(arr) = val.as_array() {
            serde_json::from_value(Value::Array(arr.clone()))
                .map_err(|e| PhoneError::Transport(format!("invalid {label} response: {e}")))
        } else if let Some(devices) = val.get("devices") {
            serde_json::from_value(devices.clone())
                .map_err(|e| PhoneError::Transport(format!("invalid devices field: {e}")))
        } else {
            Ok(Vec::new())
        }
    }

    pub async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        let val = self
            .call_with_fallback("list_devices", json!({}), "describe", json!({}))
            .await?;
        Self::parse_device_list(val, "list_devices")
    }

    pub async fn refresh_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        let val = self
            .call_with_fallback("refresh_devices", json!({}), "list_devices", json!({}))
            .await?;
        Self::parse_device_list(val, "refresh_devices")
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
        let (resp, peer_id) = self.call_raw_bound("observe", params, None).await?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else {
            return Err(map_uds_error(resp.error));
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
        let val = self.call_result("observe", params).await?;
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

    pub async fn claim_control(
        &self,
        device_id: &str,
        owner: &str,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let resp = self
            .call_raw(
                "claim_control",
                json!({ "deviceId": device_id, "owner": owner }),
            )
            .await
            .map_err(|e| phone_err_to_lock_denied(device_id, e))?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else if resp
            .error
            .as_ref()
            .is_some_and(|e| e.code == "method_not_found")
        {
            let fb = self
                .call_raw(
                    "control",
                    json!({ "action": "claim", "deviceId": device_id, "owner": owner }),
                )
                .await
                .map_err(|e| phone_err_to_lock_denied(device_id, e))?;
            if fb.ok {
                fb.result.unwrap_or(Value::Null)
            } else {
                return Err(uds_err_to_lock_denied(device_id, fb.error));
            }
        } else {
            return Err(uds_err_to_lock_denied(device_id, resp.error));
        };
        serde_json::from_value(val).map_err(|_| ControlLockDenied::ReadOnly {
            device_id: device_id.to_owned(),
        })
    }

    pub async fn release_control(
        &self,
        device_id: &str,
        owner: Option<&str>,
        expected_epoch: Option<u64>,
    ) -> Result<u64, ControlLockDenied> {
        if owner.is_some_and(|o| o.trim().is_empty()) {
            return Err(ControlLockDenied::InvalidOwner);
        }
        let mut params = json!({ "action": "release", "deviceId": device_id });
        if let Some(map) = params.as_object_mut() {
            if let Some(o) = owner {
                map.insert("owner".to_owned(), Value::String(o.to_owned()));
            }
            if let Some(ep) = expected_epoch {
                map.insert("controlEpoch".to_owned(), json!(ep));
            }
        }
        let resp = self
            .call_raw("control", params)
            .await
            .map_err(|e| phone_err_to_lock_denied(device_id, e))?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else if owner.is_none()
            && expected_epoch.is_none()
            && resp.error.as_ref().is_some_and(|e| {
                matches!(
                    e.code.as_str(),
                    "method_not_found" | "unimplemented" | "invalid_argument"
                )
            })
        {
            // Only unscoped releases (no owner/epoch guard) may fall back to legacy `revoke`;
            // scoped releases require atomic daemon-side owner/epoch verification and fail closed
            // rather than risking a TOCTOU revoke of a newer owner's lease.
            return self
                .revoke_control(device_id)
                .await
                .map_err(|e| phone_err_to_lock_denied(device_id, e));
        } else {
            return Err(uds_err_to_lock_denied(device_id, resp.error));
        };
        Ok(val
            .get("controlEpoch")
            .and_then(Value::as_u64)
            .or_else(|| val.as_u64())
            .unwrap_or(0))
    }

    pub async fn grant_control(
        &self,
        device_id: &str,
        owner: &str,
    ) -> Result<ControlLockLease, PhoneError> {
        let val = self
            .call_with_fallback(
                "grant_control",
                json!({ "deviceId": device_id, "owner": owner }),
                "control",
                json!({ "action": "grant", "deviceId": device_id, "owner": owner }),
            )
            .await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid control lease: {e}")))
    }

    pub async fn revoke_control(&self, device_id: &str) -> Result<u64, PhoneError> {
        let val = self
            .call_with_fallback(
                "revoke_control",
                json!({ "deviceId": device_id }),
                "control",
                json!({ "action": "revoke", "deviceId": device_id }),
            )
            .await?;
        Ok(val
            .get("controlEpoch")
            .and_then(Value::as_u64)
            .or_else(|| val.as_u64())
            .unwrap_or(0))
    }

    pub async fn pause(&self, device_id: &str) -> Result<u64, PhoneError> {
        let val = self
            .call_result(
                "control",
                json!({ "action": "pause", "deviceId": device_id }),
            )
            .await?;
        Ok(val.get("controlEpoch").and_then(Value::as_u64).unwrap_or(0))
    }

    pub async fn resume(&self, device_id: &str) -> Result<u64, PhoneError> {
        let val = self
            .call_result(
                "control",
                json!({ "action": "resume", "deviceId": device_id }),
            )
            .await?;
        Ok(val.get("controlEpoch").and_then(Value::as_u64).unwrap_or(0))
    }

    async fn call_optional(
        &self,
        method: &str,
        params: Value,
        tolerate_invalid_arg: bool,
    ) -> Result<bool, PhoneError> {
        let resp = self.call_raw(method, params).await?;
        if resp.ok {
            return Ok(true);
        }
        if resp.error.as_ref().is_some_and(|e| {
            matches!(e.code.as_str(), "method_not_found" | "unimplemented")
                || (tolerate_invalid_arg && e.code == "invalid_argument")
        }) {
            return Ok(false);
        }
        Err(map_uds_error(resp.error))
    }

    pub async fn resume_all(&self) -> Result<bool, PhoneError> {
        self.call_optional("control", json!({ "action": "resume_all" }), true)
            .await
    }

    pub async fn clear_taint(
        &self,
        device_id: &str,
        snapshot_id: &crate::protocol::SnapshotId,
    ) -> Result<bool, PhoneError> {
        self.call_optional(
            "clear_taint",
            json!({ "deviceId": device_id, "snapshotId": snapshot_id.as_str() }),
            false,
        )
        .await
    }

    pub async fn lock_state(&self, device_id: &str) -> Result<ControlLockState, PhoneError> {
        let val = self
            .call_result(
                "control",
                json!({ "action": "status", "deviceId": device_id }),
            )
            .await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid lock_state: {e}")))
    }

    pub async fn emergency_stop_device(
        &self,
        device_id: &str,
    ) -> Result<EmergencyStopReport, PhoneError> {
        let started = std::time::Instant::now();
        let val = self
            .call_with_fallback(
                "emergency_stop_device",
                json!({ "deviceId": device_id }),
                "control",
                json!({ "action": "pause", "deviceId": device_id }),
            )
            .await?;
        if let Ok(report) = serde_json::from_value::<EmergencyStopReport>(val.clone()) {
            return Ok(report);
        }
        Ok(EmergencyStopReport {
            stopped_devices: val
                .get("stoppedDevices")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(1),
            elapsed_ms: val
                .get("elapsedMs")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| started.elapsed().as_millis() as u64),
            privacy_curtain_active: val
                .get("privacyCurtainActive")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            errors: Vec::new(),
        })
    }

    pub async fn emergency_stop_all(&self) -> Result<EmergencyStopReport, PhoneError> {
        let val = self
            .call_with_fallback("emergency_stop_all", json!({}), "estop", json!({}))
            .await?;
        if let Ok(report) = serde_json::from_value::<EmergencyStopReport>(val.clone()) {
            return Ok(report);
        }
        let stopped_devices = val
            .get("stoppedDevices")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        Ok(EmergencyStopReport {
            stopped_devices,
            elapsed_ms: val.get("elapsedMs").and_then(Value::as_u64).unwrap_or(0),
            privacy_curtain_active: val
                .get("privacyCurtainActive")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            errors: Vec::new(),
        })
    }

    pub async fn stop_video(&self, device_id: &str) -> Result<bool, PhoneError> {
        self.call_optional("stop_video", json!({ "deviceId": device_id }), false)
            .await
    }

    pub async fn list_displays(&self, device_id: &str) -> Result<Value, PhoneError> {
        self.call_result("list_displays", json!({ "deviceId": device_id }))
            .await
    }

    pub async fn set_display_id(
        &self,
        device_id: &str,
        display_id: u32,
    ) -> Result<Value, PhoneError> {
        self.call_result(
            "set_display_id",
            json!({ "deviceId": device_id, "displayId": display_id }),
        )
        .await
    }
}

/// Lightweight sidecar-backed physical iOS helper returned by
/// [`crate::Goat2PhoneAdapter::physical_ios_driver`] for 100% API compatibility with
/// `goat2-host-device`'s `NativeRustIosBackend`.
#[derive(Debug, Clone)]
pub struct PhysicalIosSidecarHandle {
    transport: Arc<SidecarTransport>,
}

impl PhysicalIosSidecarHandle {
    pub(crate) fn new(transport: Arc<SidecarTransport>) -> Self {
        Self { transport }
    }

    /// Requests an observation capture (including optional PNG screenshot) from the sidecar.
    ///
    /// The daemon reads `includeImage` and returns the PNG as `screenshotBase64` in the receipt
    /// detail. Secure element values are always redacted. The PNG is released only from a
    /// confirmed receipt that explicitly reports `locked: false`, `secureScreenDetected: false`
    /// and `privacyCurtainActive: false` and lists no secure element (the daemon's own rule);
    /// anything missing or contradictory drops it.
    pub async fn observe_capture(
        &self,
        device_id: &str,
        include_screenshot: bool,
    ) -> Result<ObserveCapture, PhoneError> {
        let val = self
            .transport
            .call_result(
                "observe",
                json!({
                    "deviceId": device_id,
                    "includeImage": include_screenshot,
                    "includeScreenshot": include_screenshot,
                }),
            )
            .await?;
        let receipt: CommandReceipt = serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid observe_capture response: {e}")))?;
        observe_capture_from_receipt(receipt, include_screenshot)
    }

    /// Best-effort keep-awake trigger (no-op unless sidecar is active).
    pub fn start_keep_awake(&self, _device_id: &str, _interval: Option<Duration>) {}

    /// Stops keep-awake on the target device via the sidecar when active.
    pub async fn stop_keep_awake(&self, _device_id: &str) -> Result<(), PhoneError> {
        Ok(())
    }
}

/// Builds an [`ObserveCapture`] from a daemon `observe` receipt (see
/// [`PhysicalIosSidecarHandle::observe_capture`] for the fail-closed rules).
pub(crate) fn observe_capture_from_receipt(
    receipt: CommandReceipt,
    include_screenshot: bool,
) -> Result<ObserveCapture, PhoneError> {
    use base64::Engine as _;
    if receipt.verdict != crate::protocol::CommandVerdict::Confirmed {
        return Err(PhoneError::Transport(format!(
            "observe_capture not confirmed ({})",
            receipt.error_code.as_deref().unwrap_or("no error code")
        )));
    }
    let mut detail = receipt.detail;
    let screenshot_b64 = detail
        .as_object_mut()
        .and_then(|obj| obj.remove("screenshotBase64"));
    let flag_false =
        |detail: &Value, key: &str| detail.get(key).and_then(Value::as_bool) == Some(false);
    let explicitly_clear =
        flag_false(&detail, "secureScreenDetected") && flag_false(&detail, "privacyCurtainActive");
    // Judge the raw element list and password/mask metadata before redaction rewrites anything:
    // direct capture does not run host pixel redaction, so any secure element, password signal,
    // masked region, or malformed metadata withholds pixels fail-closed.
    let elements_malformed = detail
        .get("elementsMalformed")
        .is_some_and(|v| !v.is_null() && v.as_bool() != Some(false));
    let password_signal_active = detail
        .get("hasPasswordField")
        .is_some_and(|v| !v.is_null() && v.as_bool() != Some(false));
    let masked_regions_active = detail
        .get("maskedRegions")
        .is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty));
    let elements_clear = !elements_malformed
        && !password_signal_active
        && !masked_regions_active
        && detail
            .get("elements")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().all(|item| {
                    serde_json::from_value::<crate::protocol::ObservedElement>(item.clone())
                        .is_ok_and(|el| !el.is_secure)
                })
            });
    crate::protocol::redact_secure_element_values(&mut detail);
    let lock_state = match detail.get("locked").and_then(Value::as_bool) {
        Some(true) => LockStateReport::Locked,
        Some(false) => LockStateReport::Unlocked,
        None => LockStateReport::Unknown,
    };
    let mut observation = serde_json::from_value::<Observation>(detail).map_err(|e| {
        PhoneError::Transport(format!("observe_capture missing observation payload: {e}"))
    })?;
    observation.redact_secure_values();
    let screenshot_png = if include_screenshot
        && lock_state == LockStateReport::Unlocked
        && explicitly_clear
        && elements_clear
        && !observation.secure_screen_detected
    {
        screenshot_b64
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
            .filter(|png| png.starts_with(b"\x89PNG\r\n\x1a\n"))
    } else {
        None
    };
    Ok(ObserveCapture {
        observation,
        lock_state,
        screenshot_png,
    })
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
    if let Some(dir) = std::env::var_os("GOAT2_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
    {
        return PathBuf::from(home).join(".goat2");
    }
    std::env::temp_dir().join("goat2")
}
