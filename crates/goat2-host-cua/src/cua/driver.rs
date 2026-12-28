//! One running cua-driver: spawn, typed calls, shutdown.
//!
//! The driver is started as `cua-driver mcp --direct --embedded` with a cleared environment:
//! only the names goat-cu's own embedded host passes through (cua-driver-sdk embedded.rs
//! `allowed_environment_name`) plus GOAT's fixed settings, so no GOAT credential, provider key
//! or user policy file reaches it. Embedded mode ties its lifetime to this process (kqueue on
//! macOS, parent-death signal on Linux) and its TCC identity to the app the host runs in.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use cua_driver_contract::{ToolInput, ToolOutput};
use goat2_engine_api::spawn_guard::spawn_locked;
use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::transport::TokioChildProcess;
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use tokio::io::AsyncBufReadExt;

use super::cursor_sync::{FrameOutcome, HOST_CURSOR_SESSION, HostCursorFrame};
use super::{manifest, pin, window_liveness};

mod calls;
mod capabilities;
#[cfg(unix)]
mod child_process;
#[cfg(target_os = "macos")]
mod cursor_rest;
mod daemon;
mod embedded_start;
mod envelope;
mod helper_app;
mod kill_handle;
mod launch;
#[cfg(any(target_os = "linux", test))]
mod linux_env;
mod overlay_channel;
mod reply;
mod session;
mod start;
mod stdio_start;
mod tool_names;
mod tree_diff;
#[cfg(unix)]
pub(crate) mod unix_socket_guard;
pub(crate) mod win_token_guard;
mod window_reads;

pub(crate) use self::capabilities::TreeReadOcr;
#[cfg(unix)]
use self::child_process::*;
#[cfg(unix)]
pub(crate) use self::daemon::*;
#[cfg(not(unix))]
use self::daemon::*;
pub use self::envelope::*;
pub use self::helper_app::*;
pub use self::kill_handle::*;
pub use self::launch::*;
#[cfg(any(target_os = "linux", test))]
pub(crate) use self::linux_env::*;
use self::overlay_channel::*;

/// Environment variable naming the driver executable, for a host that ships none beside itself
/// (cargo runs, the live tests). A packaged app's bundled driver always wins ([DriverLaunch::for_host]).
pub const DRIVER_ENV: &str = "GOAT2_CUA_DRIVER";

/// The bundled driver's file name beside goat2-host (the Dev app: Contents/Resources/bin, where
/// scripts/build-dev-app.sh puts the release asset scripts/fetch-cua-driver.sh verified).
pub const BUNDLED_DRIVER: &str = if cfg!(windows) {
    "cua-driver.exe"
} else {
    "cua-driver"
};

/// How long one call may take before GOAT stops waiting. The driver may still have acted, so a
/// timeout is reported as unverifiable, never as "nothing happened".
pub const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// The capability manifest's file name in [DriverLaunch::state_dir].
const MANIFEST_FILE: &str = "capability-manifest.yaml";

/// Names passed through from the host environment: goat-cu's embedded allow list
/// (cua-driver-sdk/src/embedded.rs `allowed_environment_name`, unchanged from 4691caa3 to the
/// pinned 47b4f00f) minus the CUA_*
/// settings GOAT sets itself.
const PASSED_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TMP",
    "TEMP",
    "LANG",
    "SYSTEMROOT",
    "WINDIR",
    "USERPROFILE",
    "COMSPEC",
    "PATHEXT",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "CUA_DRIVER_RS_ENABLE_WAYLAND",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
    "NO_AT_BRIDGE",
    "XAUTHORITY",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "SWAYSOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "KDE_FULL_SESSION",
    "GNOME_SHELL_SESSION_MODE",
    "AT_SPI_BUS_ADDRESS",
    "NIRI_SOCKET",
    "UMBRIEL_SOCKET",
    "QT_ACCESSIBILITY",
    "GTK_MODULES",
];

/// Environment variable naming a computer use helper app (`.app`), for a host outside an app
/// bundle (cargo runs, the live tests). A packaged host uses only the helper in its own bundle.
pub const HELPER_ENV: &str = "GOAT2_CUA_HELPER";

/// CLI flag carrying the overlay/safety Unix socket descriptor to a GOAT 2 computer use helper.
/// On macOS the host launches helpers via direct `posix_spawn` (`POSIX_SPAWN_CLOEXEC_DEFAULT` +
/// `posix_spawn_file_actions_adddup2` onto fd 3) so no `pre_exec` fork+exec runs and no descriptor
/// ever has `FD_CLOEXEC` cleared in the parent process. Passing `--overlay-fd 3` exercises the
/// helper's explicit-fd path while preserving fd-3 safety-channel compatibility with older
/// installed GOAT 2 generations (during busy/deferred/rejected updates or grant-loss rollback).
pub const OVERLAY_FD_ARG: &str = "--overlay-fd";

/// Overlay/safety Unix socket descriptor placed atomically in the helper child via
/// `posix_spawn_file_actions_adddup2` on macOS (and child-only `pre_exec` on non-macOS Unix tests).
#[cfg(unix)]
const OVERLAY_CHILD_FD: libc::c_int = 3;

/// Bundle ids of the GOAT 2 computer use helpers (`GOAT Computer Use.app`, built by
/// `scripts/build-computer-use-helper.sh`). Their grants are the ones computer use counts.
pub const HELPER_BUNDLE_IDS: &[&str] = &[
    "si.goat.goat2.dev.computer-use",
    "si.goat.goat2.nightly.computer-use",
    "si.goat.goat2.computer-use",
];

/// Wire transport used to speak to a running `cua-driver` process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverTransport {
    /// JSON-RPC MCP over child stdio (used by the macOS `.app` helper and legacy direct MCP tests).
    McpStdio,
    /// Embedded daemon mode (`cua-driver serve --embedded --socket <endpoint> --parent-liveness-stdio`)
    /// using newline-delimited `DaemonRequest`/`DaemonResponse` frames over a private Unix socket
    /// or Windows Named Pipe while holding stdin open for parent-liveness teardown.
    EmbeddedDaemon,
}

/// Turn-end lifecycle reason forwarded to `cua-driver`'s `turn_ended` daemon RPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    Stop,
    Interrupt,
    SubagentStop,
}

impl From<crate::screen::app_port::TurnEndReason> for TurnEndReason {
    fn from(reason: crate::screen::app_port::TurnEndReason) -> Self {
        match reason {
            crate::screen::app_port::TurnEndReason::Stop => Self::Stop,
            crate::screen::app_port::TurnEndReason::Interrupt => Self::Interrupt,
            crate::screen::app_port::TurnEndReason::SubagentStop => Self::SubagentStop,
        }
    }
}

/// Ordered startup phases of a computer-use driver launch for exact timeout diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DriverStartupPhase {
    Resolve = 0,
    Spawn = 1,
    EndpointReady = 2,
    Metadata = 3,
    SessionInit = 4,
}

impl DriverStartupPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resolve => "resolve",
            Self::Spawn => "spawn",
            Self::EndpointReady => "endpoint_ready",
            Self::Metadata => "metadata",
            Self::SessionInit => "session_init",
        }
    }

    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Resolve,
            1 => Self::Spawn,
            2 => Self::EndpointReady,
            3 => Self::Metadata,
            _ => Self::SessionInit,
        }
    }
}

/// Atomic tracker updated across startup stages so cancellation/timeout reports the exact phase.
#[derive(Debug)]
pub struct StartupPhaseTracker(std::sync::atomic::AtomicU8);

impl StartupPhaseTracker {
    pub fn new(initial: DriverStartupPhase) -> Self {
        Self(std::sync::atomic::AtomicU8::new(initial as u8))
    }

    pub fn set(&self, phase: DriverStartupPhase) {
        self.0
            .store(phase as u8, std::sync::atomic::Ordering::Release);
    }

    pub fn get(&self) -> DriverStartupPhase {
        DriverStartupPhase::from_u8(self.0.load(std::sync::atomic::Ordering::Acquire))
    }
}

/// Deterministic cleanup summary returned by the embedded daemon's `turn_ended` RPC.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TurnEndedOutcome {
    pub session_id: String,
    pub turn_id: String,
    pub reason: TurnEndReason,
    pub idempotent_replay: bool,
    pub released_held_inputs: usize,
    pub released_leases: usize,
    pub cursor_parked: bool,
    pub handles_closed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum CuaError {
    #[error("computer use driver could not start: {0}")]
    Start(String),
    #[error(
        "computer use driver reports version {got}, GOAT pins {}",
        pin::DRIVER_VERSION
    )]
    Version { got: String },
    #[error("{tool} is not allowed by GOAT's capability manifest; nothing was sent")]
    NotAllowed { tool: String },
    #[error("{tool} request is invalid: {reason}; nothing was sent")]
    Invalid { tool: String, reason: String },
    /// The driver answered with `isError`: a refusal or a failure it reported.
    #[error("{tool}: {message}")]
    Tool {
        tool: String,
        code: Option<String>,
        message: String,
        /// The refusal or failure record as the driver sent it.
        structured: Option<Box<Value>>,
    },
    /// The call left GOAT but no usable answer came back: it may have acted.
    #[error("{tool}: no answer from the driver ({reason}); the action may have happened")]
    Unverifiable { tool: String, reason: String },
    #[error("{tool} answer does not match the pinned contract: {reason}")]
    Protocol { tool: String, reason: String },
}

/// An image content item of a driver answer (window screenshots, zoom), as sent: the caller
/// gets the picture itself, never only a count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolImage {
    pub mime_type: String,
    pub data_base64: String,
}

/// A driver answer that was not an error.
#[derive(Debug, Clone)]
pub struct ToolReply {
    pub tool: String,
    pub structured: Option<Value>,
    /// The text content items joined by newlines.
    pub text: String,
    /// Image content items in answer order.
    pub images: Vec<ToolImage>,
}

impl ToolReply {
    /// The structured result as the contract's output record (cua-driver-sdk typed_success).
    pub fn typed<O: ToolOutput>(self) -> Result<O, CuaError> {
        let tool = self.tool;
        let structured = self.structured.ok_or_else(|| CuaError::Protocol {
            tool: tool.clone(),
            reason: "no structuredContent".into(),
        })?;
        let output: O = serde_json::from_value(structured).map_err(|e| CuaError::Protocol {
            tool: tool.clone(),
            reason: e.to_string(),
        })?;
        output
            .validate()
            .map_err(|reason| CuaError::Protocol { tool, reason })?;
        Ok(output)
    }
}

/// The helper service's hello (written to stderr before the driver starts, while stdout belongs
/// to MCP): the pid of the process that holds the grants, its bundle id and the features it
/// advertises (GOAT 2 requires [super::helper::GOAT2_HELPER_FEATURES]), plus the helper's own
/// Input Monitoring preflight when it reports one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelperHello {
    pub pid: u32,
    pub bundle_id: String,
    pub features: Vec<String>,
    /// The hello's `accessibility` preflight (`AXIsProcessTrusted`) read directly inside the
    /// disclaimed helper bundle. None when the hello does not say (older helper).
    pub accessibility: Option<bool>,
    /// The hello's `screenRecording` preflight (`CGPreflightScreenCaptureAccess`) read directly
    /// inside the disclaimed helper bundle after connecting to WindowServer. None when the hello
    /// does not say (older helper).
    pub screen_recording: Option<bool>,
    /// The hello's `inputMonitoring`: whether the helper process itself may listen to input, so
    /// it can install the tap that turns a person's physical Esc into an emergency stop while
    /// ignoring the Esc the driver synthesizes. None when the hello does not say (older helper).
    pub input_monitoring: Option<bool>,
}

impl HelperHello {
    fn parse(line: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(line).ok()?;
        if value.get("type").and_then(Value::as_str) != Some("hello") {
            return None;
        }
        if value.get("protocol").and_then(Value::as_u64)
            != Some(super::helper::HELPER_PROTOCOL_VERSION)
        {
            return None;
        }
        Some(Self {
            pid: u32::try_from(value.get("pid")?.as_u64()?).ok()?,
            bundle_id: value.get("bundleId")?.as_str()?.to_owned(),
            features: super::helper::hello_features(&value),
            accessibility: value.get("accessibility").and_then(Value::as_bool),
            screen_recording: value.get("screenRecording").and_then(Value::as_bool),
            input_monitoring: value.get("inputMonitoring").and_then(Value::as_bool),
        })
    }
}

/// How long the host waits for a helper's hello after MCP is up (it is written before the
/// driver starts, so it is normally already there).
const HELLO_WAIT: Duration = Duration::from_secs(2);

/// Count of currently running drivers launched through a helper app. Used to tell the managed
/// helper installer whether a helper is busy so it never swaps binaries under an active session.
static ACTIVE_HELPERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// True while at least one driver launched through a computer use helper is active in this host.
pub fn is_helper_busy() -> bool {
    ACTIVE_HELPERS.load(std::sync::atomic::Ordering::SeqCst) > 0
}

struct ActiveHelperGuard {
    _peer_lock: Option<super::helper::HelperPeerLockGuard>,
}

impl ActiveHelperGuard {
    fn acquire(helper: Option<&HelperApp>) -> Self {
        ACTIVE_HELPERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let peer_lock = helper.and_then(|h| {
            if h.source == super::helper::HelperSource::Installed {
                h.app.parent().and_then(|root| {
                    super::helper::acquire_helper_peer_lock(root, None, Some("goat2-host")).ok()
                })
            } else {
                None
            }
        });
        Self {
            _peer_lock: peer_lock,
        }
    }
}

impl Drop for ActiveHelperGuard {
    fn drop(&mut self) {
        ACTIVE_HELPERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// EventSourceUserData tag (`"GOATCUA1"` ASCII big-endian) stamped on synthetic CGEvents by
/// `cua-driver` so the host/helper can discard driver-generated events defense-in-depth.
pub const DRIVER_EVENT_USER_DATA_TAG: i64 = 0x474F_4154_4355_4131;

/// Callback invoked immediately when the helper's overlay/safety channel emits `{"personStop": ...}`.
pub type EmergencyStopCallback = std::sync::Arc<dyn Fn(String) + Send + Sync>;

/// Callback invoked when the helper's overlay/safety channel emits `{"humanInput": ...}`.
pub type HumanInputCallback =
    std::sync::Arc<dyn Fn(i64, Option<super::input_log::InputKind>) + Send + Sync>;

/// Callback invoked with whether the helper's physical Esc tap is live: the value of each
/// `{"escapeTap": <bool>}` frame on the overlay/safety channel, then `false` once when that
/// channel's reader ends (EOF, a read error, or the driver dropping it), since no channel means
/// no tap the host can hear. A helper older than the frame never calls it with `true`.
pub type EscapeTapCallback = std::sync::Arc<dyn Fn(bool) + Send + Sync>;

/// Callbacks wired to the helper's overlay/safety channel (`--overlay-fd` on GOAT 2 helpers).
#[derive(Default, Clone)]
pub struct DriverCallbacks {
    pub on_emergency_stop: Option<EmergencyStopCallback>,
    pub on_human_input: Option<HumanInputCallback>,
    pub on_escape_tap: Option<EscapeTapCallback>,
}

/// Overlay command acknowledgement sent back over the helper's overlay/safety channel
/// (`{"ack": <seq>, "ok"?: <bool>, "reason"?: <str>}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayAck {
    pub ok: bool,
    pub reason: Option<String>,
}

/// Result of sending an overlay command and waiting for its matching `ack`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayHideOutcome {
    NoChannel,
    Confirmed,
    Unconfirmed(Option<String>),
    TimedOut,
    ChannelClosed,
}

type PendingOverlayAcks = std::sync::Arc<
    std::sync::Mutex<std::collections::HashMap<u64, tokio::sync::oneshot::Sender<OverlayAck>>>,
>;

/// Handle returned by [CuaDriver::enqueue_overlay_wait] after synchronously pushing a command onto
/// fd 3 so callers can await its acknowledgement outside any mutex.
pub struct PendingOverlayWait {
    acks: PendingOverlayAcks,
    seq: u64,
    rx: Option<tokio::sync::oneshot::Receiver<OverlayAck>>,
    immediate: Option<OverlayHideOutcome>,
}

impl PendingOverlayWait {
    pub async fn wait(mut self, timeout: Duration) -> OverlayHideOutcome {
        if let Some(outcome) = self.immediate.take() {
            self.seq = 0;
            return outcome;
        }
        let Some(rx) = self.rx.take() else {
            self.seq = 0;
            return OverlayHideOutcome::NoChannel;
        };
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(OverlayAck { ok: true, .. })) => {
                self.seq = 0;
                OverlayHideOutcome::Confirmed
            }
            Ok(Ok(OverlayAck { ok: false, reason })) => {
                self.seq = 0;
                OverlayHideOutcome::Unconfirmed(reason)
            }
            Ok(Err(_)) => {
                self.seq = 0;
                OverlayHideOutcome::ChannelClosed
            }
            Err(_) => {
                // Drop removes `self.seq` from `self.acks` both on timeout and if `wait()` is
                // cancelled mid-await.
                OverlayHideOutcome::TimedOut
            }
        }
    }
}

impl Drop for PendingOverlayWait {
    fn drop(&mut self) {
        if self.seq > 0 {
            self.acks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.seq);
        }
    }
}

/// Orphan-free Windows process tree lifecycle backed by an anonymous Win32 Job Object
/// (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) and a duplicated process handle for `GetExitCodeProcess`.
#[cfg(windows)]
mod win_process;

/// Defense-in-depth check for the driver's `GOATCUA1` synthetic event user-data tag.
#[cfg_attr(not(unix), allow(dead_code))]
fn is_driver_tagged_user_data(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Number(n)) => {
            n.as_i64() == Some(DRIVER_EVENT_USER_DATA_TAG)
                || n.as_u64() == Some(DRIVER_EVENT_USER_DATA_TAG as u64)
        }
        Some(Value::String(s)) => {
            s == "GOATCUA1" || s.parse::<i64>().ok() == Some(DRIVER_EVENT_USER_DATA_TAG)
        }
        _ => false,
    }
}

/// Parses an fd 3 `{"humanInput": ...}` frame into `(at_ms, kind)`, discarding driver-tagged
/// `GOATCUA1` events and malformed/negative/non-finite ages.
#[cfg_attr(not(unix), allow(dead_code))]
fn parse_human_input_event(
    msg: &Value,
    now_ms: i64,
) -> Option<(i64, Option<super::input_log::InputKind>)> {
    let hi = msg.get("humanInput")?.as_object()?;
    if is_driver_tagged_user_data(hi.get("userData")) {
        return None;
    }
    let age_ms = match hi.get("ageMs") {
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                if i < 0 {
                    return None;
                }
                i
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).unwrap_or(i64::MAX)
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() || f < 0.0 {
                    return None;
                }
                f as i64
            } else {
                return None;
            }
        }
        None => 0,
        Some(_) => return None,
    };
    let at = now_ms.saturating_sub(age_ms.max(0));
    let kind = match hi.get("source").and_then(Value::as_str) {
        Some("pointer") => Some(super::input_log::InputKind::Pointer),
        Some("keyboard") => Some(super::input_log::InputKind::Keyboard),
        _ => None,
    };
    Some((at, kind))
}

#[cfg(target_os = "macos")]
mod macos_spawn;

struct OverlayTaskGuard(Vec<tokio::task::JoinHandle<()>>);

impl Drop for OverlayTaskGuard {
    fn drop(&mut self) {
        for task in self.0.drain(..) {
            task.abort();
        }
    }
}

struct EmbeddedDaemonClient {
    endpoint: String,
    liveness_stdin: std::sync::Arc<std::sync::Mutex<Option<tokio::process::ChildStdin>>>,
    child: std::sync::Arc<tokio::sync::Mutex<Option<tokio::process::Child>>>,
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    eof_tx: tokio::sync::watch::Sender<bool>,
    eof_rx: tokio::sync::watch::Receiver<bool>,
    reads: window_reads::WindowReads,
}

impl Drop for EmbeddedDaemonClient {
    fn drop(&mut self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.eof_tx.send_replace(true);
        let _ = self
            .liveness_stdin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        #[cfg(unix)]
        remove_socket_if_socket(Path::new(&self.endpoint));
    }
}

enum DriverBackend {
    McpStdio(RunningService<RoleClient, ()>),
    EmbeddedDaemon(EmbeddedDaemonClient),
}

struct AppliedDriverManifest {
    text: String,
    sha256: String,
}

/// Result of inspecting a running driver's advertised inputSchema for a specific tool parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolParamSupport {
    /// The driver's advertised schema includes the tool and explicitly declares the parameter.
    Supported,
    /// The driver's advertised schema includes the tool and does NOT declare the parameter.
    Unsupported,
    /// The schema lookup failed, timed out, or omitted the tool (not cached so later calls retry).
    Unverifiable,
}

/// Minimum `cua-driver` version that watches `CUA_DRIVER_CAPABILITY_MANIFEST_FILE` by SHA-256
/// and applies atomic host rewrites without a cold process restart.
pub const MANIFEST_HOT_RELOAD_MIN_DRIVER_VERSION: &str = "0.73.1-goat.15";

/// Only Linux (`platform-linux`) has zero OCR implementation in the pinned `cua-driver` release
/// (`pin::DRIVER_VERSION`). On macOS and Windows, `get_window_state` supports automatic
/// spatial-void OCR when `include_ocr` is omitted, so text-only mode must see `include_ocr` in
/// the driver's schema and send `"include_ocr": false` explicitly.
pub(crate) fn driver_version_confirms_no_implicit_ocr_for_os(version: &str, os: &str) -> bool {
    os == "linux" && version.trim() == pin::DRIVER_VERSION
}

pub(crate) fn driver_version_confirms_no_implicit_ocr(version: &str) -> bool {
    driver_version_confirms_no_implicit_ocr_for_os(version, std::env::consts::OS)
}

/// A running driver. Dropping it kills the child; [CuaDriver::shutdown] closes it cleanly.
pub struct CuaDriver {
    backend: DriverBackend,
    manifest: std::sync::Mutex<AppliedDriverManifest>,
    manifest_state_dir: Option<PathBuf>,
    /// Whether a helper answers repeated reads from notifications, asked once per driver.
    ax_revision_reads: tokio::sync::OnceCell<bool>,
    advertised_tool_params:
        tokio::sync::OnceCell<std::collections::HashMap<String, std::collections::HashSet<String>>>,
    pid: Option<u32>,
    version: String,
    helper: Option<HelperHello>,
    abort_tx: tokio::sync::watch::Sender<bool>,
    abort_rx: tokio::sync::watch::Receiver<bool>,
    #[cfg(not(target_os = "macos"))]
    transport_eof: Option<tokio::sync::watch::Receiver<bool>>,
    overlay_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    overlay_seq: std::sync::atomic::AtomicU64,
    overlay_acks: PendingOverlayAcks,
    _overlay_tasks: OverlayTaskGuard,
    /// The child's process group, ended with the driver (used on non-`macos_spawn` Unix paths;
    /// macOS `posix_spawn` helpers coordinate group kill + reaping exclusively through
    /// `child_lifecycle`).
    _group: Option<ProcessGroup>,
    #[cfg(target_os = "macos")]
    child_lifecycle: Option<std::sync::Arc<macos_spawn::ChildLifecycle>>,
    #[cfg(windows)]
    win_lifecycle: Option<std::sync::Arc<win_process::WinChildLifecycle>>,
    _active_helper: Option<ActiveHelperGuard>,
    shared_session: Option<super::helper::SharedHelperSessionLease>,
    mcp_flags: std::sync::atomic::AtomicU8,
    #[cfg(test)]
    in_memory_test_driver: bool,
}

impl CuaDriver {
    /// Returns the active MCP session mode flags (`compact`, `read_only`).
    pub fn mcp_flags(&self) -> McpSessionFlags {
        McpSessionFlags::from_bits(self.mcp_flags.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Updates MCP session mode flags on this running driver instance.
    pub fn set_mcp_flags(&self, flags: McpSessionFlags) {
        self.mcp_flags
            .store(flags.to_bits(), std::sync::atomic::Ordering::Release);
    }

    /// True when this running driver observes atomic on-disk updates to
    /// `CUA_DRIVER_CAPABILITY_MANIFEST_FILE` without needing a cold process restart.
    ///
    /// The reload is GOAT's addition to the driver: an upstream build reads its manifest once and would leave a newly
    /// approved app out without a word, so only a GOAT build counts.
    ///
    /// Direct drivers require `cua-driver >= 0.73.1-goat.15` (where SHA-256 manifest reload
    /// landed); helper-launched drivers also require the helper to advertise `"manifestHotReload"`.
    pub fn supports_manifest_hot_reload(&self) -> bool {
        if self.manifest_state_dir.is_none() {
            return false;
        }
        if !crate::cua::desktop::input_plan::driver_version_at_least(
            &self.version,
            MANIFEST_HOT_RELOAD_MIN_DRIVER_VERSION,
        ) || !self.version.contains("-goat.")
        {
            return false;
        }
        match &self.helper {
            None => true,
            Some(helper) => helper.features.iter().any(|f| f == "manifestHotReload"),
        }
    }

    /// True when the currently applied capability manifest allows `tool`.
    pub(crate) fn manifest_allows_tool(&self, tool: &str) -> bool {
        let guard = self.manifest.lock().unwrap_or_else(|e| e.into_inner());
        manifest::manifest_allows_tool(&guard.text, tool)
    }

    /// True for the settle wait of a driver behind GOAT's helper. The helper answers it itself,
    /// within the apps of the same manifest, so the driver's tool list says nothing about it.
    pub(crate) fn helper_answers(&self, tool: &str) -> bool {
        self.helper.is_some() && tool == super::capabilities::WAIT_FOR_WINDOW_SETTLE_TOOL
    }

    /// Latest SHA-256 digest of the capability manifest published for this driver.
    pub fn manifest_sha256(&self) -> String {
        self.manifest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sha256
            .clone()
    }

    /// Atomically updates `CUA_DRIVER_CAPABILITY_MANIFEST_FILE`, the in-memory manifest text,
    /// and the applied SHA-256 digest under a single lock when `manifest_text`'s SHA-256 differs
    /// from the currently applied digest. Returns `Ok(true)` when a new file was written,
    /// `Ok(false)` when the digest was already applied.
    pub fn reload_capability_manifest(&self, manifest_text: &str) -> std::io::Result<bool> {
        let Some(state_dir) = self.manifest_state_dir.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "driver has no manifest state directory",
            ));
        };
        let next_sha = capability_manifest_sha256(manifest_text);
        let mut guard = self.manifest.lock().unwrap_or_else(|e| e.into_inner());
        if guard.sha256 == next_sha {
            return Ok(false);
        }
        let (_, written_sha) = write_capability_manifest_atomic(state_dir, manifest_text)?;
        guard.text = manifest_text.to_owned();
        guard.sha256 = written_sha;
        Ok(true)
    }

    /// Whether get_window_state here takes a notification revision. Asked once: a schema that
    /// could not be read means no for this driver, and reads take the ordinary way.
    pub async fn reports_ax_revision(&self) -> bool {
        if !cfg!(any(target_os = "macos", test)) {
            return false;
        }
        *self
            .ax_revision_reads
            .get_or_init(|| async {
                self.tool_param_support(
                    "get_window_state",
                    crate::cua::desktop::observe::delta::AX_REVISION_PARAM,
                )
                .await
                    == ToolParamSupport::Supported
            })
            .await
    }

    /// Queries the running driver's advertised tool inputSchema properties, caching ONLY
    /// successful lookups. Failed or timed-out lookups return [ToolParamSupport::Unverifiable]
    /// without poisoning the cache so subsequent calls can recover.
    pub async fn tool_param_support(&self, tool: &str, param: &str) -> ToolParamSupport {
        let Ok(map) = self
            .advertised_tool_params
            .get_or_try_init(|| self.fetch_advertised_tool_params())
            .await
        else {
            return ToolParamSupport::Unverifiable;
        };
        match map.get(tool) {
            Some(params) if params.contains(param) => ToolParamSupport::Supported,
            Some(_) => ToolParamSupport::Unsupported,
            None => ToolParamSupport::Unverifiable,
        }
    }

    async fn fetch_advertised_tool_params(
        &self,
    ) -> Result<std::collections::HashMap<String, std::collections::HashSet<String>>, ()> {
        let mut out: std::collections::HashMap<String, std::collections::HashSet<String>> =
            std::collections::HashMap::new();
        let probe_timeout = if cfg!(test) {
            Duration::from_millis(300)
        } else {
            Duration::from_secs(2)
        };
        match &self.backend {
            DriverBackend::McpStdio(client) => {
                let tools = tokio::time::timeout(probe_timeout, client.list_all_tools())
                    .await
                    .map_err(|_| ())?
                    .map_err(|_| ())?;
                for tool in tools {
                    let Some(obj) = tool
                        .input_schema
                        .get("properties")
                        .and_then(Value::as_object)
                        .filter(|obj| !obj.is_empty())
                    else {
                        continue;
                    };
                    out.insert(tool.name.into_owned(), obj.keys().cloned().collect());
                }
                if out.is_empty() {
                    return Err(());
                }
                Ok(out)
            }
            DriverBackend::EmbeddedDaemon(daemon) => {
                let req = DaemonRequest {
                    method: "list".into(),
                    name: None,
                    args: None,
                    session_id: None,
                    observation_origin: Some(DaemonObservationOrigin::Direct),
                };
                let deadline = tokio::time::Instant::now() + probe_timeout;
                let resp = daemon_exchange_raw(&daemon.endpoint, &req, deadline)
                    .await
                    .map_err(|_| ())?;
                if !resp.ok {
                    return Err(());
                }
                let tools = resp
                    .result
                    .as_ref()
                    .and_then(|v| v.get("tools"))
                    .and_then(Value::as_array)
                    .ok_or(())?;
                for entry in tools {
                    let Some(name) = entry.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(obj) = entry
                        .get("inputSchema")
                        .or_else(|| entry.get("input_schema"))
                        .and_then(|s| s.get("properties"))
                        .and_then(Value::as_object)
                        .filter(|obj| !obj.is_empty())
                    else {
                        continue;
                    };
                    out.insert(name.to_owned(), obj.keys().cloned().collect());
                }
                if out.is_empty() {
                    return Err(());
                }
                Ok(out)
            }
        }
    }

    /// Cross-platform in-memory MCP driver for unit tests (runs on Windows, macOS, and Linux
    /// without spawning external shells or child processes).
    #[cfg(test)]
    pub(crate) fn from_test_mcp_service(
        client: RunningService<RoleClient, ()>,
        version: String,
        manifest: String,
    ) -> Self {
        let manifest_sha = capability_manifest_sha256(&manifest);
        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);
        Self {
            backend: DriverBackend::McpStdio(client),
            manifest: std::sync::Mutex::new(AppliedDriverManifest {
                text: manifest,
                sha256: manifest_sha,
            }),
            manifest_state_dir: None,
            advertised_tool_params: tokio::sync::OnceCell::new(),
            ax_revision_reads: tokio::sync::OnceCell::new(),
            pid: None,
            version,
            helper: None,
            abort_tx,
            abort_rx,
            #[cfg(not(target_os = "macos"))]
            transport_eof: None,
            overlay_tx: None,
            overlay_seq: std::sync::atomic::AtomicU64::new(0),
            overlay_acks: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            _overlay_tasks: OverlayTaskGuard(Vec::new()),
            _group: None,
            #[cfg(target_os = "macos")]
            child_lifecycle: None,
            #[cfg(windows)]
            win_lifecycle: None,
            _active_helper: None,
            shared_session: None,
            mcp_flags: std::sync::atomic::AtomicU8::new(0),
            in_memory_test_driver: true,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_state_dir(mut self, state_dir: PathBuf) -> Self {
        self.manifest_state_dir = Some(state_dir);
        self
    }
}

#[cfg(not(target_os = "macos"))]
// Report EOF before rmcp waits for its child cleanup, so in-flight calls can fence promptly.
struct EofTransport {
    inner: TokioChildProcess,
    eof: tokio::sync::watch::Sender<bool>,
}

#[cfg(not(target_os = "macos"))]
impl rmcp::transport::Transport<RoleClient> for EofTransport {
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: rmcp::service::TxJsonRpcMessage<RoleClient>,
    ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.inner.send(item)
    }

    async fn receive(&mut self) -> Option<rmcp::service::RxJsonRpcMessage<RoleClient>> {
        let message = self.inner.receive().await;
        if message.is_none() {
            self.eof.send_replace(true);
        }
        message
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.inner.close().await
    }
}

/// A child started as the leader of its own process group: dropping this sends SIGKILL to the
/// whole group, so a helper's service and driver never outlive the host's handle on them.
pub struct ProcessGroup(pub u32);

impl ProcessGroup {
    /// Whether the group's leader is still this process's unreaped child (running or a zombie):
    /// only then can the group id not have been handed to another group. waitid with WNOWAIT
    /// reaps nothing; a leader already reaped answers ECHILD.
    pub fn leader_unreaped(&self) -> bool {
        #[cfg(unix)]
        {
            is_child_leader_unreaped(self.0)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // Only while the leader is still ours (lane G P2): once it has been reaped and its group
        // is gone, the id may belong to an unrelated group, which must never be signalled.
        #[cfg(unix)]
        if self.leader_unreaped()
            && let Ok(pgid) = libc::pid_t::try_from(self.0)
        {
            // SAFETY: signals only the group whose leader is this host's unreaped child.
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
}

use self::reply::{reply_from_parts, write_private};

#[cfg(test)]
mod tests;
