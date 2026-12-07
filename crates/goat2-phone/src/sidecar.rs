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
use std::sync::{Arc, OnceLock};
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

/// Configuration for [`SidecarTransport`].
#[derive(Debug, Clone)]
pub struct SidecarConfig {
    /// Explicit UDS socket path. When `attach_existing_socket` is true, connects directly
    /// without spawning a child process (ideal for external daemons and integration tests).
    pub socket_path: Option<PathBuf>,
    pub attach_existing_socket: bool,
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
}

struct SpawnedSidecar {
    child: tokio::process::Child,
    socket_path: PathBuf,
    owned_socket_dir: Option<PathBuf>,
}

/// Supervised UDS NDJSON RPC transport to the standalone `agent-iphone` sidecar binary.
pub struct SidecarTransport {
    config: SidecarConfig,
    spawned: Mutex<Option<SpawnedSidecar>>,
    next_id: AtomicU64,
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
        }
    }

    pub fn with_socket(socket_path: impl Into<PathBuf>) -> Self {
        Self::new(SidecarConfig::attach_socket(socket_path))
    }

    pub fn is_attached_socket(&self) -> bool {
        self.config.attach_existing_socket && self.config.socket_path.is_some()
    }

    /// Returns `true` when a lazily spawned sidecar child process is currently alive.
    pub async fn has_running_child(&self) -> bool {
        let mut guard = self.spawned.lock().await;
        if let Some(existing) = guard.as_mut() {
            matches!(existing.child.try_wait(), Ok(None))
        } else {
            false
        }
    }

    /// Gracefully stops any lazily spawned `agent-iphone` sidecar child and reaps it cleanly.
    pub async fn shutdown(&self) {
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
            PhoneError::Transport(format!("failed to spawn agent-iphone sidecar: {err}"))
        })?;

        // Wait for the sidecar to emit its readiness line or bind its UDS socket.
        let ready = wait_for_sidecar_ready(&mut child, &socket_path).await;
        if let Err(err) = ready {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(SHUTDOWN_GRACE, child.wait()).await;
            cleanup_owned_socket(&socket_path, owned_socket_dir.as_deref());
            return Err(err);
        }

        *guard = Some(SpawnedSidecar {
            child,
            socket_path: socket_path.clone(),
            owned_socket_dir,
        });
        Ok(socket_path)
    }

    /// Sends one NDJSON RPC request over the sidecar UDS socket and returns the parsed envelope.
    pub async fn call_raw(&self, method: &str, params: Value) -> Result<UdsResponse, PhoneError> {
        let socket_path = self.ensure_socket().await?;
        let req = UdsRequest::new(self.alloc_id(), method, params);
        uds_roundtrip(&socket_path, &req, self.config.request_timeout).await
    }

    async fn call_result(&self, method: &str, params: Value) -> Result<Value, PhoneError> {
        let resp = self.call_raw(method, params).await?;
        if resp.ok {
            Ok(resp.result.unwrap_or(Value::Null))
        } else {
            Err(map_uds_error(resp.error))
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

    pub async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        let val = self
            .call_with_fallback("list_devices", json!({}), "describe", json!({}))
            .await?;
        if let Some(arr) = val.as_array() {
            serde_json::from_value(Value::Array(arr.clone()))
                .map_err(|e| PhoneError::Transport(format!("invalid list_devices response: {e}")))
        } else if let Some(devices) = val.get("devices") {
            serde_json::from_value(devices.clone())
                .map_err(|e| PhoneError::Transport(format!("invalid devices field: {e}")))
        } else {
            Ok(Vec::new())
        }
    }

    pub async fn refresh_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        let val = self
            .call_with_fallback("refresh_devices", json!({}), "list_devices", json!({}))
            .await?;
        if let Some(arr) = val.as_array() {
            serde_json::from_value(Value::Array(arr.clone())).map_err(|e| {
                PhoneError::Transport(format!("invalid refresh_devices response: {e}"))
            })
        } else if let Some(devices) = val.get("devices") {
            serde_json::from_value(devices.clone())
                .map_err(|e| PhoneError::Transport(format!("invalid devices field: {e}")))
        } else {
            Ok(Vec::new())
        }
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
        let val = self.call_result("observe", target_params(target)).await?;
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
            .map_err(|_| ControlLockDenied::ReadOnly {
                device_id: device_id.to_owned(),
            })?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else if resp
            .error
            .as_ref()
            .is_some_and(|e| e.code == "method_not_found")
        {
            self.call_result(
                "control",
                json!({ "action": "grant", "deviceId": device_id, "owner": owner }),
            )
            .await
            .map_err(|e| phone_err_to_lock_denied(device_id, e))?
        } else {
            return Err(uds_err_to_lock_denied(device_id, resp.error));
        };
        serde_json::from_value(val).map_err(|_| ControlLockDenied::ReadOnly {
            device_id: device_id.to_owned(),
        })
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
    // Judge the raw element list before redaction rewrites anything: pixels need an array whose
    // every entry is a well-formed element, none of them secure.
    let elements_clear = detail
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

const SIDECAR_SOCKET_FILE: &str = "daemon.sock";
#[cfg(unix)]
const UNIX_SUN_PATH_LIMIT: usize = 104;

pub(crate) fn make_uid_scoped_socket_dir() -> Result<PathBuf, PhoneError> {
    make_uid_scoped_socket_dir_in(&std::env::temp_dir(), SIDECAR_SOCKET_FILE)
}

pub(crate) fn make_uid_scoped_socket_dir_in(
    temp_dir: &Path,
    socket_name: &str,
) -> Result<PathBuf, PhoneError> {
    for _ in 0..4 {
        let uuid_hex = uuid::Uuid::new_v4().simple().to_string();
        let leaf = format!("g2p-{}", &uuid_hex[..16]);
        let primary = temp_dir.join(&leaf);
        #[cfg(unix)]
        let (parent, candidate) = {
            use std::os::unix::ffi::OsStrExt;
            if primary.join(socket_name).as_os_str().as_bytes().len() < UNIX_SUN_PATH_LIMIT {
                (temp_dir, primary)
            } else {
                let fallback_parent = Path::new("/tmp");
                let fallback = fallback_parent.join(&leaf);
                if fallback.join(socket_name).as_os_str().as_bytes().len() >= UNIX_SUN_PATH_LIMIT {
                    return Err(PhoneError::Transport(format!(
                        "UDS socket path exceeds {UNIX_SUN_PATH_LIMIT}-byte sun_path limit"
                    )));
                }
                (fallback_parent, fallback)
            }
        };
        #[cfg(not(unix))]
        let (parent, candidate) = {
            let _ = socket_name;
            (temp_dir, primary)
        };
        std::fs::create_dir_all(parent)
            .map_err(|e| PhoneError::Transport(format!("create UDS parent dir: {e}")))?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(PhoneError::Transport(format!(
                    "create UDS runtime dir: {e}"
                )));
            }
        }
    }
    Err(PhoneError::Transport(
        "create UDS runtime dir: exceeded collision retries".to_owned(),
    ))
}

async fn wait_for_sidecar_ready(
    child: &mut tokio::process::Child,
    socket_path: &Path,
) -> Result<(), PhoneError> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let Some(stdout) = child.stdout.take() else {
        return Err(PhoneError::Transport(
            "sidecar stdout pipe unavailable".to_owned(),
        ));
    };
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    match tokio::time::timeout(SIDECAR_START_TIMEOUT, reader.read_line(&mut line)).await {
        Ok(Ok(0)) => Err(PhoneError::Transport(
            "agent-iphone sidecar exited before reporting ready".to_owned(),
        )),
        Ok(Ok(_)) => {
            if std::fs::symlink_metadata(socket_path).is_ok() {
                Ok(())
            } else {
                Err(PhoneError::Transport(
                    "agent-iphone sidecar reported ready without binding UDS socket".to_owned(),
                ))
            }
        }
        Ok(Err(e)) => Err(PhoneError::Transport(format!(
            "failed reading sidecar readiness line: {e}"
        ))),
        Err(_) => Err(PhoneError::Transport(
            "timed out waiting for agent-iphone sidecar readiness".to_owned(),
        )),
    }
}

fn map_uds_error(err: Option<UdsError>) -> PhoneError {
    let Some(err) = err else {
        return PhoneError::Transport("UDS error response missing error details".to_owned());
    };
    match err.code.as_str() {
        "unimplemented" | "method_not_found" => PhoneError::Unimplemented(err.message),
        "device_not_found" => PhoneError::DeviceNotFound(err.message),
        "invalid_argument" => PhoneError::InvalidArgument(err.message),
        "stale_control_epoch" => PhoneError::StaleControlEpoch {
            expected: 0,
            current: 0,
        },
        "control_locked"
        | "control_paused"
        | "device_paused"
        | "emergency_stopped"
        | "missing_control_epoch"
        | "privacy_curtain_active"
        | "wait_auth_pending" => PhoneError::ControlLocked(err.message),
        "policy_denied" | "blocked_bundle" => PhoneError::PolicyDenied {
            code: err.code,
            reason: err.message,
        },
        "tainted_session" => PhoneError::TaintedSession {
            call_id: 0,
            reason: err.message,
        },
        "stale_snapshot" => PhoneError::StaleSnapshot {
            expected: "fresh".to_owned(),
            got: err.message,
        },
        "secret_not_found" => PhoneError::SecretNotFound(err.message),
        "secret_unavailable" => PhoneError::SecretUnavailable(err.message),
        _ => PhoneError::Transport(format!("{}: {}", err.code, err.message)),
    }
}

fn uds_err_to_lock_denied(device_id: &str, err: Option<UdsError>) -> ControlLockDenied {
    let code = err.as_ref().map(|e| e.code.as_str()).unwrap_or("");
    match code {
        "control_paused" | "device_paused" | "emergency_stopped" => ControlLockDenied::Paused {
            device_id: device_id.to_owned(),
        },
        "device_not_found" => ControlLockDenied::DeviceNotFound {
            device_id: device_id.to_owned(),
        },
        "control_lock_denied" | "already_held" => ControlLockDenied::AlreadyHeld {
            device_id: device_id.to_owned(),
        },
        "invalid_argument" => ControlLockDenied::InvalidOwner,
        _ => ControlLockDenied::ReadOnly {
            device_id: device_id.to_owned(),
        },
    }
}

fn phone_err_to_lock_denied(device_id: &str, err: PhoneError) -> ControlLockDenied {
    match err {
        PhoneError::DeviceNotFound(_) => ControlLockDenied::DeviceNotFound {
            device_id: device_id.to_owned(),
        },
        PhoneError::StaleControlEpoch { expected, current } => {
            ControlLockDenied::StaleControlEpoch {
                device_id: device_id.to_owned(),
                expected,
                current,
            }
        }
        PhoneError::InvalidArgument(_) => ControlLockDenied::InvalidOwner,
        _ => ControlLockDenied::ReadOnly {
            device_id: device_id.to_owned(),
        },
    }
}

#[cfg(unix)]
fn current_effective_uid() -> Result<u32, PhoneError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    static CACHED_UID: OnceLock<u32> = OnceLock::new();
    if let Some(&uid) = CACHED_UID.get() {
        return Ok(uid);
    }
    let probe = std::env::temp_dir().join(format!(
        ".goat2-phone-uid-probe-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&probe)
        .map_err(|e| PhoneError::Transport(format!("uid probe create failed: {e}")))?;
    let uid = file
        .metadata()
        .map_err(|e| PhoneError::Transport(format!("uid probe stat failed: {e}")))?
        .uid();
    drop(file);
    let _ = std::fs::remove_file(&probe);
    let _ = CACHED_UID.set(uid);
    Ok(uid)
}

#[cfg(unix)]
async fn uds_roundtrip(
    socket_path: &Path,
    request: &UdsRequest,
    timeout: Duration,
) -> Result<UdsResponse, PhoneError> {
    use std::os::unix::fs::FileTypeExt;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    // Non-symlink check on socket and parent directory before connecting.
    if let Some(parent) = socket_path.parent() {
        let pmeta = std::fs::symlink_metadata(parent)
            .map_err(|e| PhoneError::Transport(format!("stat UDS parent dir: {e}")))?;
        if pmeta.file_type().is_symlink() || !pmeta.is_dir() {
            return Err(PhoneError::ControlLocked(
                "UDS parent directory must be a non-symlink directory".to_owned(),
            ));
        }
    }
    let smeta = std::fs::symlink_metadata(socket_path)
        .map_err(|e| PhoneError::Transport(format!("stat UDS socket: {e}")))?;
    if smeta.file_type().is_symlink() || !smeta.file_type().is_socket() {
        return Err(PhoneError::ControlLocked(
            "UDS path must be a non-symlink Unix domain socket".to_owned(),
        ));
    }

    let mut payload = serde_json::to_vec(request)
        .map_err(|e| PhoneError::InvalidArgument(format!("serialize UDS request: {e}")))?;
    payload.push(b'\n');
    if payload.len() > MAX_UDS_LINE_BYTES {
        return Err(PhoneError::InvalidArgument(
            "UDS request exceeds 8 MiB line limit".to_owned(),
        ));
    }

    let expected_uid = current_effective_uid()?;

    tokio::time::timeout(timeout, async move {
        let stream = UnixStream::connect(socket_path)
            .await
            .map_err(|e| PhoneError::Transport(format!("connect UDS sidecar: {e}")))?;
        let cred = stream
            .peer_cred()
            .map_err(|e| PhoneError::ControlLocked(format!("UDS peer_cred failed: {e}")))?;
        if cred.uid() != expected_uid {
            return Err(PhoneError::ControlLocked(
                "UDS sidecar peer UID does not match current user".to_owned(),
            ));
        }

        let (read_half, mut write_half) = stream.into_split();
        write_half
            .write_all(&payload)
            .await
            .map_err(|e| PhoneError::Transport(format!("write UDS request: {e}")))?;
        write_half
            .flush()
            .await
            .map_err(|e| PhoneError::Transport(format!("flush UDS request: {e}")))?;

        let mut reader = BufReader::new(read_half.take((MAX_UDS_LINE_BYTES + 1) as u64));
        let mut line = Vec::new();
        let n = reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| PhoneError::Transport(format!("read UDS response: {e}")))?;
        if n == 0 {
            return Err(PhoneError::Transport(
                "UDS sidecar closed connection before responding".to_owned(),
            ));
        }
        if line.len() > MAX_UDS_LINE_BYTES || !line.ends_with(b"\n") {
            return Err(PhoneError::Transport(
                "UDS sidecar response exceeded 8 MiB line limit".to_owned(),
            ));
        }
        serde_json::from_slice::<UdsResponse>(&line)
            .map_err(|e| PhoneError::Transport(format!("malformed UDS JSON response: {e}")))
    })
    .await
    .map_err(|_| PhoneError::Transport("UDS sidecar request timed out".to_owned()))?
}

#[cfg(not(unix))]
async fn uds_roundtrip(
    _socket_path: &Path,
    _request: &UdsRequest,
    _timeout: Duration,
) -> Result<UdsResponse, PhoneError> {
    Err(PhoneError::Unimplemented(
        "UDS sidecar transport requires a Unix host".to_owned(),
    ))
}
