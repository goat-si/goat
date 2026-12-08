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
use super::{manifest, pin};

mod calls;
#[cfg(unix)]
mod child_process;
mod daemon;
mod embedded_start;
mod envelope;
mod helper_app;
mod kill_handle;
mod launch;
#[cfg(any(target_os = "linux", test))]
mod linux_env;
mod overlay_channel;
mod session;
mod start;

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
mod macos_spawn {
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    use rmcp::RoleClient;
    use rmcp::service::{RxJsonRpcMessage, TxJsonRpcMessage};
    use rmcp::transport::Transport;
    use rmcp::transport::async_rw::AsyncRwTransport;

    use super::{OVERLAY_CHILD_FD, is_child_leader_unreaped, signal_child};

    const CHILD_MIN_SRC_FD: libc::c_int = OVERLAY_CHILD_FD + 1;
    const GRACEFUL_WAIT_TIMEOUT: Duration = Duration::from_secs(3);

    fn set_cloexec(fd: &OwnedFd) -> std::io::Result<()> {
        let raw = fd.as_raw_fd();
        // SAFETY: `fd` is an open descriptor owned by this caller.
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if flags & libc::FD_CLOEXEC == 0 {
            // SAFETY: setting `FD_CLOEXEC` on our owned descriptor.
            if unsafe { libc::fcntl(raw, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn clear_nonblocking(fd: &OwnedFd) -> std::io::Result<()> {
        let raw = fd.as_raw_fd();
        // SAFETY: `fd` is an open descriptor owned by this caller.
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if flags & libc::O_NONBLOCK != 0 {
            // SAFETY: clearing `O_NONBLOCK` on our owned child pipe end; `FD_CLOEXEC` is
            // controlled by `F_SETFD` and remains untouched.
            if unsafe { libc::fcntl(raw, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Moves `fd` to a descriptor `>= min_fd` with `FD_CLOEXEC` set atomically so `adddup2`
    /// onto `0..=3` can never collide with any source descriptor.
    fn ensure_fd_at_least(fd: OwnedFd, min_fd: libc::c_int) -> std::io::Result<OwnedFd> {
        let raw = fd.as_raw_fd();
        if raw >= min_fd {
            set_cloexec(&fd)?;
            return Ok(fd);
        }
        // SAFETY: `raw` is open and owned by `fd`; `F_DUPFD_CLOEXEC` duplicates it atomically
        // onto the lowest available descriptor `>= min_fd` with `FD_CLOEXEC` set.
        let duped = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, min_fd) };
        if duped < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `duped` is a freshly created descriptor owned solely here.
        let moved = unsafe { OwnedFd::from_raw_fd(duped) };
        drop(fd);
        Ok(moved)
    }

    /// Creates an anonymous pipe on macOS with `FD_CLOEXEC` set atomically in the kernel on
    /// both descriptors at `open()` time (zero `pipe()` -> `F_SETFD` leak window). Uses a `0600`
    /// FIFO in the already-verified `0700` `dir`, opens both ends with `O_CLOEXEC | O_NOFOLLOW |
    /// O_NONBLOCK`, verifies matching user-owned `S_IFIFO` `(st_dev, st_ino)`, and unlinks the
    /// path immediately. Both returned descriptors start `O_NONBLOCK` and `FD_CLOEXEC`.
    fn make_atomic_cloexec_pipe(dir: &Path) -> std::io::Result<(OwnedFd, OwnedFd)> {
        struct UnlinkOnDrop(CString);
        impl Drop for UnlinkOnDrop {
            fn drop(&mut self) {
                // SAFETY: `self.0` is a valid NUL-terminated path created in `dir`.
                unsafe {
                    libc::unlink(self.0.as_ptr());
                }
            }
        }

        let fifo_path = dir.join(format!(
            ".cua-pipe-{}-{}.fifo",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let fifo_c = os_str_to_cstring(fifo_path.as_os_str())?;
        // SAFETY: `fifo_c` is a valid NUL-terminated path inside user-owned `0700` `dir`.
        if unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let unlink_guard = UnlinkOnDrop(fifo_c);

        // SAFETY: `O_CLOEXEC` sets `FD_CLOEXEC` atomically at open time; `O_NOFOLLOW` refuses
        // symlinks; `O_NONBLOCK` returns immediately before the writer opens.
        let r_raw = unsafe {
            libc::open(
                unlink_guard.0.as_ptr(),
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if r_raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `r_raw` is a newly opened descriptor owned exclusively here.
        let read_fd = unsafe { OwnedFd::from_raw_fd(r_raw) };

        // SAFETY: `read_fd` is already open on the FIFO, so `O_WRONLY | O_NONBLOCK` succeeds
        // immediately with `FD_CLOEXEC` set atomically in the kernel.
        let w_raw = unsafe {
            libc::open(
                unlink_guard.0.as_ptr(),
                libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if w_raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `w_raw` is a newly opened descriptor owned exclusively here.
        let write_fd = unsafe { OwnedFd::from_raw_fd(w_raw) };

        // Unlink immediately so the FIFO stays anonymous on disk.
        drop(unlink_guard);

        // SAFETY: `stat` is plain data; `fstat` only reads our owned descriptors.
        let (r_stat, w_stat, me) = unsafe {
            let mut rs: libc::stat = std::mem::zeroed();
            let mut ws: libc::stat = std::mem::zeroed();
            if libc::fstat(read_fd.as_raw_fd(), &mut rs) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fstat(write_fd.as_raw_fd(), &mut ws) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            (rs, ws, libc::geteuid())
        };
        if (r_stat.st_mode & libc::S_IFMT) != libc::S_IFIFO
            || (w_stat.st_mode & libc::S_IFMT) != libc::S_IFIFO
            || r_stat.st_uid != me
            || r_stat.st_dev != w_stat.st_dev
            || r_stat.st_ino != w_stat.st_ino
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "anonymous pipe inode verification failed",
            ));
        }

        Ok((read_fd, write_fd))
    }

    fn os_str_to_cstring(s: &OsStr) -> std::io::Result<CString> {
        CString::new(s.as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "argument or path contains interior NUL byte",
            )
        })
    }

    struct FileActionsGuard(libc::posix_spawn_file_actions_t);

    impl FileActionsGuard {
        fn new() -> std::io::Result<Self> {
            let mut raw: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
            // SAFETY: initializes `posix_spawn_file_actions_t`.
            let rc = unsafe { libc::posix_spawn_file_actions_init(&mut raw) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            Ok(Self(raw))
        }

        fn add_dup2(&mut self, src: libc::c_int, dst: libc::c_int) -> std::io::Result<()> {
            // SAFETY: `self.0` is an initialized file actions object.
            let rc = unsafe { libc::posix_spawn_file_actions_adddup2(&mut self.0, src, dst) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            Ok(())
        }

        fn add_chdir(&mut self, cwd: &CString) -> std::io::Result<()> {
            // SAFETY: `self.0` is initialized and `cwd` is a valid NUL-terminated path.
            let rc =
                unsafe { libc::posix_spawn_file_actions_addchdir_np(&mut self.0, cwd.as_ptr()) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            Ok(())
        }
    }

    impl Drop for FileActionsGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` was initialized in `FileActionsGuard::new`.
            unsafe {
                let _ = libc::posix_spawn_file_actions_destroy(&mut self.0);
            }
        }
    }

    struct SpawnAttrGuard(libc::posix_spawnattr_t);

    impl SpawnAttrGuard {
        fn new() -> std::io::Result<Self> {
            let mut raw: libc::posix_spawnattr_t = std::ptr::null_mut();
            // SAFETY: initializes `posix_spawnattr_t`.
            let rc = unsafe { libc::posix_spawnattr_init(&mut raw) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            Ok(Self(raw))
        }
    }

    impl Drop for SpawnAttrGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` was initialized in `SpawnAttrGuard::new`.
            unsafe {
                let _ = libc::posix_spawnattr_destroy(&mut self.0);
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ReapState {
        /// Direct child `pid` has not been reaped by `waitpid` yet; because `pid` remains our
        /// unreaped direct child, XNU guarantees neither PID `pid` nor PGID `pid` can be recycled
        /// by any unrelated process.
        Unreaped(libc::pid_t),
        /// A single blocking reaper exclusively owns waiting for leader `pid`, draining any
        /// descendants in PGID `pid` while `pid` remains unreaped as the kernel ownership anchor,
        /// and calling `waitpid(pid, 0)` only once PGID `pid` is empty.
        Reaping,
        /// Leader `pid` exited, all PGID `pid` descendants exited before `waitpid`, and `pid` has
        /// now been reaped (or `waitid` confirmed `ECHILD`); zero signals may ever be sent again.
        Reaped,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum LeaderState {
        Running,
        Zombie,
        NotOurChild,
        /// waitid failed with an error other than ECHILD/EINTR: neither alive nor gone is
        /// proven, so callers send no signal, reap nothing and keep the stop unconfirmed.
        Unknown,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ReapPoll {
        StillRunning,
        Reaping,
        Reaped,
    }

    /// `<sys/proc_info.h>`: list PIDs belonging to a single process group (`pgid`).
    const PROC_PGRP_ONLY: u32 = 2;

    /// Queries our direct child `pid` WITHOUT reaping (`WNOWAIT`), retrying `EINTR`.
    fn query_leader_state(pid: libc::pid_t) -> LeaderState {
        let Ok(u_pid) = u32::try_from(pid) else {
            return LeaderState::NotOurChild;
        };
        if u_pid <= 1 {
            return LeaderState::NotOurChild;
        }
        loop {
            // SAFETY: `siginfo_t` is plain data; `waitid(WNOWAIT)` inspects our own child without
            // reaping it.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    u_pid,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if r == 0 {
                return if info.si_pid == 0 {
                    LeaderState::Running
                } else {
                    LeaderState::Zombie
                };
            }
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return leader_state_for_waitid_errno(std::io::Error::last_os_error().raw_os_error());
        }
    }

    /// Only ECHILD proves the leader is no longer our child; any other waitid error fails closed.
    fn leader_state_for_waitid_errno(errno: Option<libc::c_int>) -> LeaderState {
        if errno == Some(libc::ECHILD) {
            LeaderState::NotOurChild
        } else {
            LeaderState::Unknown
        }
    }

    /// Waits up to `deadline` for our unreaped direct child `pid` to exit WITHOUT reaping it
    /// (`WNOWAIT`), preserving `pid` as the kernel ownership anchor for PGID `pid`.
    fn wait_leader_exit_unreaped(pid: libc::pid_t, deadline: std::time::Instant) -> LeaderState {
        loop {
            match query_leader_state(pid) {
                LeaderState::Running => {
                    if std::time::Instant::now() >= deadline {
                        return LeaderState::Running;
                    }
                    std::thread::sleep(super::SIGTERM_POLL);
                }
                other => return other,
            }
        }
    }

    /// Returns `true` if any process OTHER than the unreaped group leader `leader_pid` still
    /// belongs to process group `leader_pid`, failing closed (`true`) on query errors or cap
    /// exhaustion. Caller MUST hold `leader_pid` unreaped so PGID `leader_pid` cannot be reused.
    fn has_live_pgrp_descendants(leader_pid: libc::pid_t) -> bool {
        let Ok(pgid) = u32::try_from(leader_pid) else {
            return false;
        };
        if pgid <= 1 {
            return false;
        }
        // SAFETY: null buffer queries the required byte count from XNU `libproc`.
        let estimated =
            unsafe { libc::proc_listpids(PROC_PGRP_ONLY, pgid, std::ptr::null_mut(), 0) };
        if estimated < 0 {
            return true;
        }
        if estimated == 0 {
            return false;
        }
        let pid_size = std::mem::size_of::<libc::pid_t>();
        let mut cap_pids = (estimated as usize / pid_size).saturating_add(16).max(16);
        const MAX_CAP_PIDS: usize = 65_536;
        loop {
            let mut buf: Vec<libc::pid_t> = vec![0; cap_pids];
            let Ok(buf_bytes) = libc::c_int::try_from(cap_pids.saturating_mul(pid_size)) else {
                return true;
            };
            // SAFETY: `buf` is uniquely owned and `buf_bytes` equals its byte length.
            let got = unsafe {
                libc::proc_listpids(
                    PROC_PGRP_ONLY,
                    pgid,
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf_bytes,
                )
            };
            if got < 0 {
                return true;
            }
            let count = (got as usize) / pid_size;
            if buf[..count].iter().any(|&p| p > 0 && p != leader_pid) {
                return true;
            }
            if count < cap_pids {
                return false;
            }
            if cap_pids >= MAX_CAP_PIDS {
                return true;
            }
            cap_pids = cap_pids.saturating_mul(2).min(MAX_CAP_PIDS);
        }
    }

    /// Single-owner coordinator for every signal, liveness query, and reap of one `posix_spawn`
    /// helper child. Shared by `PosixSpawnTransport`, `CuaDriver`, and `DriverKillHandle` so
    /// signalling and reaping can never race (preventing signals to recycled PIDs/groups) and
    /// cancelling `close()` can never launch a second concurrent `waitpid`.
    pub(super) struct ChildLifecycle {
        state: Mutex<ReapState>,
        done: Condvar,
        transport_eof: tokio::sync::watch::Sender<bool>,
    }

    impl ChildLifecycle {
        pub(super) fn new(pid: libc::pid_t) -> Arc<Self> {
            let (transport_eof, _) = tokio::sync::watch::channel(false);
            Arc::new(Self {
                state: Mutex::new(ReapState::Unreaped(pid)),
                done: Condvar::new(),
                transport_eof,
            })
        }

        pub(super) fn mark_transport_eof(&self) {
            // `send_replace` retains `true` even when no subscriber currently exists (e.g., EOF
            // occurring between tool calls), so subsequent `is_transport_eof()` and
            // `subscribe_transport_eof()` calls observe the closed state.
            let _ = self.transport_eof.send_replace(true);
        }

        pub(super) fn is_transport_eof(&self) -> bool {
            *self.transport_eof.borrow()
        }

        pub(super) fn subscribe_transport_eof(&self) -> tokio::sync::watch::Receiver<bool> {
            self.transport_eof.subscribe()
        }

        pub(super) fn pid(&self) -> Option<u32> {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Unreaped(pid) => u32::try_from(pid).ok(),
                ReapState::Reaping | ReapState::Reaped => None,
            }
        }

        pub(super) fn is_running(&self) -> bool {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Unreaped(pid) => matches!(query_leader_state(pid), LeaderState::Running),
                ReapState::Reaping | ReapState::Reaped => false,
            }
        }

        pub(super) fn is_alive(&self, is_group: bool) -> bool {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Unreaped(pid) => match query_leader_state(pid) {
                    LeaderState::NotOurChild => {
                        *guard = ReapState::Reaped;
                        self.done.notify_all();
                        false
                    }
                    LeaderState::Running => true,
                    LeaderState::Unknown => true,
                    LeaderState::Zombie => {
                        if has_live_pgrp_descendants(pid) {
                            // Keep leader `pid` unreaped as the kernel ownership anchor until all
                            // descendants in PGID `pid` exit.
                            is_group
                        } else {
                            let mut status: libc::c_int = 0;
                            // SAFETY: `pid` is our unreaped zombie and PGID `pid` has zero
                            // remaining descendants, so reaping cannot race with PGID signals.
                            let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                            if waited == pid
                                || (waited < 0
                                    && std::io::Error::last_os_error().raw_os_error()
                                        == Some(libc::ECHILD))
                            {
                                *guard = ReapState::Reaped;
                                self.done.notify_all();
                                false
                            } else {
                                true
                            }
                        }
                    }
                },
                // `force_kill_and_start_reap` transitions to `Reaping` BEFORE the single reaper
                // finishes waiting for the leader, draining descendants, and reaping the leader.
                ReapState::Reaping => true,
                ReapState::Reaped => false,
            }
        }

        #[cfg(test)]
        pub(super) fn is_reaped(&self) -> bool {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            *guard == ReapState::Reaped
        }

        #[cfg(test)]
        pub(super) fn set_reaping_for_test(&self) {
            *self.state.lock().unwrap_or_else(|e| e.into_inner()) = ReapState::Reaping;
        }

        #[cfg(test)]
        pub(super) fn set_reaped_for_test(&self) {
            *self.state.lock().unwrap_or_else(|e| e.into_inner()) = ReapState::Reaped;
        }

        #[cfg(test)]
        pub(super) async fn wait_until_reap_cycle_ends_for_test(self: &Arc<Self>) {
            self.wait_until_reap_cycle_ends().await;
        }

        /// Sends `sig` to the unreaped child (or its process group) while holding the lifecycle
        /// mutex, guaranteeing `waitpid` cannot reap the child and allow PID/PGID reuse between
        /// the unreaped check and `killpg`/`kill`.
        pub(super) fn signal(&self, is_group: bool, sig: libc::c_int) -> bool {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Unreaped(pid) => {
                    let Ok(u_pid) = u32::try_from(pid) else {
                        return false;
                    };
                    match query_leader_state(pid) {
                        LeaderState::NotOurChild => {
                            *guard = ReapState::Reaped;
                            self.done.notify_all();
                            false
                        }
                        LeaderState::Running => {
                            signal_child(u_pid, is_group, sig);
                            true
                        }
                        LeaderState::Unknown => false,
                        LeaderState::Zombie => {
                            if is_group && has_live_pgrp_descendants(pid) {
                                // SAFETY: leader `pid` is still our unreaped zombie under
                                // `self.state`, so PGID `pid` cannot be recycled.
                                unsafe {
                                    let _ = libc::killpg(pid, sig);
                                }
                                true
                            } else {
                                false
                            }
                        }
                    }
                }
                ReapState::Reaping | ReapState::Reaped => false,
            }
        }

        fn try_reap_nonblocking(&self) -> ReapPoll {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Reaped => ReapPoll::Reaped,
                ReapState::Reaping => ReapPoll::Reaping,
                ReapState::Unreaped(pid) => match query_leader_state(pid) {
                    LeaderState::NotOurChild => {
                        *guard = ReapState::Reaped;
                        self.done.notify_all();
                        ReapPoll::Reaped
                    }
                    LeaderState::Running | LeaderState::Unknown => ReapPoll::StillRunning,
                    LeaderState::Zombie => {
                        if has_live_pgrp_descendants(pid) {
                            // SAFETY: leader `pid` is still our unreaped zombie, so PGID `pid`
                            // stays reserved; sweep descendants WITHOUT reaping `pid` yet.
                            unsafe {
                                let _ = libc::killpg(pid, libc::SIGKILL);
                            }
                            return ReapPoll::StillRunning;
                        }
                        let mut status: libc::c_int = 0;
                        // SAFETY: `pid` is our unreaped zombie and PGID `pid` has zero descendants.
                        let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                        if waited == pid
                            || (waited < 0
                                && std::io::Error::last_os_error().raw_os_error()
                                    == Some(libc::ECHILD))
                        {
                            *guard = ReapState::Reaped;
                            self.done.notify_all();
                            ReapPoll::Reaped
                        } else {
                            ReapPoll::StillRunning
                        }
                    }
                },
            }
        }

        /// Idempotently transitions `Unreaped(pid) -> Reaping` under the mutex, sends `SIGKILL`
        /// to the child's process group under the same mutex, and starts at most ONE blocking
        /// reaper task that keeps leader `pid` unreaped until every PGID descendant has exited,
        /// only then calling `waitpid(pid, 0)` to transition `Reaping -> Reaped`. If the leader or
        /// any descendant outlives `SIGTERM_GRACE`, returns to `Unreaped(pid)` without reaping so
        /// PGID ownership remains kernel-anchored and the engine stays fenced.
        pub(super) fn force_kill_and_start_reap(self: &Arc<Self>) {
            let pid_to_reap = {
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                match *guard {
                    ReapState::Reaped | ReapState::Reaping => return,
                    ReapState::Unreaped(pid) => match query_leader_state(pid) {
                        LeaderState::NotOurChild => {
                            *guard = ReapState::Reaped;
                            self.done.notify_all();
                            return;
                        }
                        // Unproven ownership: send no signal and stay unreaped (fenced).
                        LeaderState::Unknown => return,
                        LeaderState::Zombie => {
                            if !has_live_pgrp_descendants(pid) {
                                let mut status: libc::c_int = 0;
                                // SAFETY: `pid` is our unreaped zombie and PGID `pid` is empty.
                                let waited =
                                    unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                                if waited == pid
                                    || (waited < 0
                                        && std::io::Error::last_os_error().raw_os_error()
                                            == Some(libc::ECHILD))
                                {
                                    *guard = ReapState::Reaped;
                                    self.done.notify_all();
                                    return;
                                }
                            }
                            // SAFETY: leader `pid` is still our unreaped zombie, so PGID `pid` is
                            // kernel-anchored and cannot be recycled.
                            unsafe {
                                let _ = libc::killpg(pid, libc::SIGKILL);
                            }
                            *guard = ReapState::Reaping;
                            pid
                        }
                        LeaderState::Running => {
                            // SAFETY: signals only the process group led by our unreaped child.
                            if unsafe { libc::killpg(pid, libc::SIGKILL) } != 0 {
                                // SAFETY: fallback to the unreaped direct child itself.
                                unsafe {
                                    libc::kill(pid, libc::SIGKILL);
                                }
                            }
                            *guard = ReapState::Reaping;
                            pid
                        }
                    },
                }
            };

            let lifecycle = Arc::clone(self);
            let reap = move || {
                let deadline = std::time::Instant::now() + super::SIGTERM_GRACE;
                let final_state = match wait_leader_exit_unreaped(pid_to_reap, deadline) {
                    LeaderState::NotOurChild => ReapState::Reaped,
                    LeaderState::Running | LeaderState::Unknown => ReapState::Unreaped(pid_to_reap),
                    LeaderState::Zombie => {
                        while has_live_pgrp_descendants(pid_to_reap) {
                            // SAFETY: `pid_to_reap` is still our unreaped zombie, so PGID
                            // `pid_to_reap` cannot be recycled by any unrelated process.
                            unsafe {
                                let _ = libc::killpg(pid_to_reap, libc::SIGKILL);
                            }
                            if std::time::Instant::now() >= deadline {
                                break;
                            }
                            std::thread::sleep(super::SIGTERM_POLL);
                        }
                        if has_live_pgrp_descendants(pid_to_reap) {
                            ReapState::Unreaped(pid_to_reap)
                        } else {
                            reap_blocking(pid_to_reap);
                            ReapState::Reaped
                        }
                    }
                };
                let mut guard = lifecycle.state.lock().unwrap_or_else(|e| e.into_inner());
                *guard = final_state;
                lifecycle.done.notify_all();
            };
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn_blocking(reap);
            } else {
                reap();
            }
        }

        async fn wait_until_reap_cycle_ends(self: &Arc<Self>) {
            let lifecycle = Arc::clone(self);
            let _ = tokio::task::spawn_blocking(move || {
                let guard = lifecycle.state.lock().unwrap_or_else(|e| e.into_inner());
                let _guard = lifecycle
                    .done
                    .wait_while(guard, |state| *state == ReapState::Reaping)
                    .unwrap_or_else(|e| e.into_inner());
            })
            .await;
        }

        pub(super) async fn wait_or_kill_and_reap(self: &Arc<Self>, timeout: Duration) {
            let deadline = tokio::time::Instant::now() + timeout;
            loop {
                match self.try_reap_nonblocking() {
                    ReapPoll::Reaped => return,
                    ReapPoll::Reaping => {
                        self.wait_until_reap_cycle_ends().await;
                        return;
                    }
                    ReapPoll::StillRunning => {}
                }
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            self.force_kill_and_start_reap();
            self.wait_until_reap_cycle_ends().await;
        }
    }

    fn kill_unreaped_child_group(pid: libc::pid_t) {
        if let Ok(u_pid) = u32::try_from(pid)
            && is_child_leader_unreaped(u_pid)
        {
            // SAFETY: signals only the process group led by our unreaped direct child.
            if unsafe { libc::killpg(pid, libc::SIGKILL) } != 0 {
                // SAFETY: fallback to the unreaped direct child itself.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    fn reap_blocking(pid: libc::pid_t) {
        let mut status: libc::c_int = 0;
        loop {
            // SAFETY: `pid` is our own unreaped direct child.
            let r = unsafe { libc::waitpid(pid, &mut status, 0) };
            if r == pid
                || (r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR))
            {
                break;
            }
        }
    }

    /// Bridges a macOS anonymous FIFO read end into Tokio's `AsyncRead` without relying on
    /// `kqueue` `EV_EOF`. On macOS XNU, `fifo_kqfilter` does not emit `EV_EOF` on `EVFILT_READ`
    /// when the last writer closes an unlinked `mkfifo`, which leaves
    /// `tokio::net::unix::pipe::Receiver` blocked until call deadlines even after the helper
    /// exits or closes stdout/stderr. A blocking `read(2)` on the `O_CLOEXEC` FIFO wakes
    /// immediately with `0` bytes on writer close while preserving atomic `O_CLOEXEC` creation.
    pub(super) struct FifoAsyncReader {
        rx: tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
        pending: Vec<u8>,
        offset: usize,
    }

    impl tokio::io::AsyncRead for FifoAsyncReader {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            if buf.remaining() == 0 {
                return std::task::Poll::Ready(Ok(()));
            }
            loop {
                if self.offset < self.pending.len() {
                    let avail = &self.pending[self.offset..];
                    let take = avail.len().min(buf.remaining());
                    buf.put_slice(&avail[..take]);
                    self.offset += take;
                    if self.offset == self.pending.len() {
                        self.pending.clear();
                        self.offset = 0;
                    }
                    return std::task::Poll::Ready(Ok(()));
                }
                match self.rx.poll_recv(cx) {
                    std::task::Poll::Pending => return std::task::Poll::Pending,
                    std::task::Poll::Ready(Some(Ok(chunk))) => {
                        if chunk.is_empty() {
                            continue;
                        }
                        self.pending = chunk;
                        self.offset = 0;
                    }
                    std::task::Poll::Ready(Some(Err(err))) => {
                        return std::task::Poll::Ready(Err(err));
                    }
                    std::task::Poll::Ready(None) => return std::task::Poll::Ready(Ok(())),
                }
            }
        }
    }

    fn spawn_fifo_async_reader(
        read_fd: OwnedFd,
        thread_name: &'static str,
    ) -> std::io::Result<FifoAsyncReader> {
        clear_nonblocking(&read_fd)?;
        let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(32);
        std::thread::Builder::new()
            .name(thread_name.to_owned())
            .spawn(move || {
                let mut buf = vec![0u8; 8192];
                loop {
                    // SAFETY: `read_fd` is exclusively owned by this thread and `buf` is valid for
                    // writes of up to `buf.len()` bytes.
                    let n = unsafe {
                        libc::read(
                            read_fd.as_raw_fd(),
                            buf.as_mut_ptr().cast::<libc::c_void>(),
                            buf.len(),
                        )
                    };
                    if n < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.raw_os_error() == Some(libc::EINTR) {
                            continue;
                        }
                        let _ = tx.blocking_send(Err(err));
                        break;
                    }
                    if n == 0 {
                        break;
                    }
                    let count = usize::try_from(n).unwrap_or(0);
                    if tx.blocking_send(Ok(buf[..count].to_vec())).is_err() {
                        break;
                    }
                }
            })?;
        Ok(FifoAsyncReader {
            rx,
            pending: Vec::new(),
            offset: 0,
        })
    }

    #[cfg(test)]
    pub(super) fn make_atomic_cloexec_pipe_for_test(
        dir: &Path,
    ) -> std::io::Result<(OwnedFd, OwnedFd)> {
        make_atomic_cloexec_pipe(dir)
    }

    #[cfg(test)]
    pub(super) fn spawn_fifo_async_reader_for_test(
        read_fd: OwnedFd,
    ) -> std::io::Result<FifoAsyncReader> {
        spawn_fifo_async_reader(read_fd, "cua-helper-fifo-test")
    }

    /// MCP client transport backed by a helper spawned directly with macOS `posix_spawn`:
    /// zero `pre_exec`, zero `fork()`, atomic `O_CLOEXEC` pipes, and single-owner reaping.
    pub(super) struct PosixSpawnTransport {
        lifecycle: Arc<ChildLifecycle>,
        transport: AsyncRwTransport<RoleClient, FifoAsyncReader, tokio::net::unix::pipe::Sender>,
    }

    impl PosixSpawnTransport {
        pub(super) fn id(&self) -> Option<u32> {
            self.lifecycle.pid()
        }

        pub(super) fn lifecycle(&self) -> Arc<ChildLifecycle> {
            Arc::clone(&self.lifecycle)
        }
    }

    impl Drop for PosixSpawnTransport {
        fn drop(&mut self) {
            self.lifecycle.force_kill_and_start_reap();
        }
    }

    impl Transport<RoleClient> for PosixSpawnTransport {
        type Error = std::io::Error;

        fn send(
            &mut self,
            item: TxJsonRpcMessage<RoleClient>,
        ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
            self.transport.send(item)
        }

        fn receive(
            &mut self,
        ) -> impl std::future::Future<Output = Option<RxJsonRpcMessage<RoleClient>>> + Send
        {
            let lifecycle = Arc::clone(&self.lifecycle);
            let fut = self.transport.receive();
            async move {
                let msg = fut.await;
                if msg.is_none() {
                    lifecycle.mark_transport_eof();
                }
                msg
            }
        }

        async fn close(&mut self) -> Result<(), Self::Error> {
            let res = self.transport.close().await;
            self.lifecycle
                .wait_or_kill_and_reap(GRACEFUL_WAIT_TIMEOUT)
                .await;
            res
        }
    }

    pub(super) struct SpawnedHelper {
        pub(super) transport: PosixSpawnTransport,
        pub(super) stderr: FifoAsyncReader,
        pub(super) overlay_host: std::os::unix::net::UnixStream,
    }

    /// Spawns a macOS computer use helper via kernel `posix_spawn` with
    /// `POSIX_SPAWN_CLOEXEC_DEFAULT`, `POSIX_SPAWN_SETPGROUP`, `POSIX_SPAWN_SETSIGDEF` (SIGPIPE),
    /// `POSIX_SPAWN_SETSIGMASK`, `posix_spawn_file_actions_addchdir_np`, and atomic child-only
    /// `posix_spawn_file_actions_adddup2` onto fds 0/1/2/3.
    ///
    /// Neither the overlay socket nor any stdio descriptor ever has `FD_CLOEXEC` cleared in the
    /// parent process, so unrelated concurrent spawns in the host cannot inherit them.
    pub(super) fn spawn_helper(
        executable: &Path,
        args: &[&OsStr],
        env: &[(String, String)],
        cwd: &Path,
    ) -> std::io::Result<SpawnedHelper> {
        let resolved_exe = if executable.is_relative() {
            std::env::current_dir()?.join(executable)
        } else {
            executable.to_path_buf()
        };
        #[cfg(test)]
        let (spawn_path, prefix_args) =
            crate::cua::test_script::resolve_test_script_exec(&resolved_exe)
                .unwrap_or_else(|| (resolved_exe.clone(), Vec::new()));
        #[cfg(not(test))]
        let (spawn_path, prefix_args): (std::path::PathBuf, Vec<std::ffi::OsString>) =
            (resolved_exe.clone(), Vec::new());
        let exe_c = os_str_to_cstring(spawn_path.as_os_str())?;
        let cwd_c = os_str_to_cstring(cwd.as_os_str())?;

        let mut argv_c = Vec::with_capacity(prefix_args.len() + args.len() + 1);
        argv_c.push(exe_c.clone());
        for arg in &prefix_args {
            argv_c.push(os_str_to_cstring(arg.as_os_str())?);
        }
        for arg in args {
            argv_c.push(os_str_to_cstring(arg)?);
        }
        let mut argv_ptrs: Vec<*mut libc::c_char> =
            argv_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
        argv_ptrs.push(std::ptr::null_mut());

        // Deduplicate env keys (last wins, matching std::process::Command::envs).
        let mut deduped: Vec<(&str, &str)> = Vec::with_capacity(env.len());
        for (k, v) in env {
            if let Some(slot) = deduped.iter_mut().find(|(ek, _)| *ek == k.as_str()) {
                slot.1 = v.as_str();
            } else {
                deduped.push((k.as_str(), v.as_str()));
            }
        }
        let mut envp_c = Vec::with_capacity(deduped.len());
        for (k, v) in deduped {
            if k.contains('=') || k.as_bytes().contains(&0) || v.as_bytes().contains(&0) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "invalid helper environment entry",
                ));
            }
            envp_c.push(CString::new(format!("{k}={v}")).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "helper environment contains NUL byte",
                )
            })?);
        }
        let mut envp_ptrs: Vec<*mut libc::c_char> =
            envp_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
        envp_ptrs.push(std::ptr::null_mut());

        let (stdin_r, stdin_w) = make_atomic_cloexec_pipe(cwd)?;
        let (stdout_r, stdout_w) = make_atomic_cloexec_pipe(cwd)?;
        let (stderr_r, stderr_w) = make_atomic_cloexec_pipe(cwd)?;
        let (overlay_host, overlay_child_stream) = super::overlay_channel_pair()?;
        overlay_host.set_nonblocking(true)?;
        // Child ends must be blocking (matching standard stdio pipes); parent ends keep O_NONBLOCK
        // for Tokio pipe registration. `FD_CLOEXEC` was set atomically at open() and is never cleared.
        clear_nonblocking(&stdin_r)?;
        clear_nonblocking(&stdout_w)?;
        clear_nonblocking(&stderr_w)?;

        // Ensure every child source descriptor is >= 4 with FD_CLOEXEC intact so adddup2 onto
        // 0, 1, 2, 3 has zero overlap and parent descriptors remain strictly close-on-exec.
        let stdin_r = ensure_fd_at_least(stdin_r, CHILD_MIN_SRC_FD)?;
        let stdout_w = ensure_fd_at_least(stdout_w, CHILD_MIN_SRC_FD)?;
        let stderr_w = ensure_fd_at_least(stderr_w, CHILD_MIN_SRC_FD)?;
        let overlay_child =
            ensure_fd_at_least(OwnedFd::from(overlay_child_stream), CHILD_MIN_SRC_FD)?;

        let mut actions = FileActionsGuard::new()?;
        actions.add_chdir(&cwd_c)?;
        actions.add_dup2(stdin_r.as_raw_fd(), libc::STDIN_FILENO)?;
        actions.add_dup2(stdout_w.as_raw_fd(), libc::STDOUT_FILENO)?;
        actions.add_dup2(stderr_w.as_raw_fd(), libc::STDERR_FILENO)?;
        actions.add_dup2(overlay_child.as_raw_fd(), OVERLAY_CHILD_FD)?;

        let mut attr = SpawnAttrGuard::new()?;
        // SAFETY: `attr.0` is initialized; flags isolate child fds, start a new process group,
        // clear inherited signal mask, and reset SIGPIPE to SIG_DFL (matching Rust std).
        unsafe {
            let flags = (libc::POSIX_SPAWN_CLOEXEC_DEFAULT
                | libc::POSIX_SPAWN_SETPGROUP
                | libc::POSIX_SPAWN_SETSIGDEF
                | libc::POSIX_SPAWN_SETSIGMASK) as libc::c_short;
            let rc = libc::posix_spawnattr_setflags(&mut attr.0, flags);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            let rc = libc::posix_spawnattr_setpgroup(&mut attr.0, 0);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            let mut sigdef: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut sigdef);
            libc::sigaddset(&mut sigdef, libc::SIGPIPE);
            let rc = libc::posix_spawnattr_setsigdefault(&mut attr.0, &sigdef);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            let mut sigmask: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut sigmask);
            let rc = libc::posix_spawnattr_setsigmask(&mut attr.0, &sigmask);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
        }

        let mut child_pid: libc::pid_t = 0;
        // `POSIX_SPAWN_CLOEXEC_DEFAULT` already keeps the helper from inheriting anything else; the
        // spawn lock is taken anyway so every spawn in the host goes through it (spawn_guard).
        // SAFETY: all pointers (`exe_c`, `actions.0`, `attr.0`, `argv_ptrs`, `envp_ptrs`) are
        // valid and null-terminated for the duration of this synchronous `posix_spawn` call.
        let rc = super::spawn_locked(|| unsafe {
            libc::posix_spawn(
                &mut child_pid,
                exe_c.as_ptr(),
                &actions.0,
                &attr.0,
                argv_ptrs.as_ptr(),
                envp_ptrs.as_ptr(),
            )
        });
        // Close all child ends in the parent immediately (on both success and failure) so EOF
        // fires cleanly when the helper exits.
        drop(stdin_r);
        drop(stdout_w);
        drop(stderr_w);
        drop(overlay_child);
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc));
        }

        let stdin_tx =
            tokio::net::unix::pipe::Sender::from_owned_fd(stdin_w).inspect_err(|_| {
                kill_unreaped_child_group(child_pid);
                reap_blocking(child_pid);
            })?;
        let stdout_rx =
            spawn_fifo_async_reader(stdout_r, "cua-helper-stdout").inspect_err(|_| {
                kill_unreaped_child_group(child_pid);
                reap_blocking(child_pid);
            })?;
        let stderr_rx =
            spawn_fifo_async_reader(stderr_r, "cua-helper-stderr").inspect_err(|_| {
                kill_unreaped_child_group(child_pid);
                reap_blocking(child_pid);
            })?;

        let transport = PosixSpawnTransport {
            lifecycle: ChildLifecycle::new(child_pid),
            transport: AsyncRwTransport::new(stdout_rx, stdin_tx),
        };
        Ok(SpawnedHelper {
            transport,
            stderr: stderr_rx,
            overlay_host,
        })
    }

    #[cfg(test)]
    mod waitid_errno_tests {
        use super::*;

        #[test]
        fn only_echild_proves_the_leader_is_no_longer_our_child() {
            assert_eq!(
                leader_state_for_waitid_errno(Some(libc::ECHILD)),
                LeaderState::NotOurChild
            );
            assert_eq!(
                leader_state_for_waitid_errno(Some(libc::EINVAL)),
                LeaderState::Unknown
            );
            assert_eq!(leader_state_for_waitid_errno(None), LeaderState::Unknown);
        }
    }
}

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

/// A running driver. Dropping it kills the child; [CuaDriver::shutdown] closes it cleanly.
pub struct CuaDriver {
    backend: DriverBackend,
    manifest: String,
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

impl CuaDriver {
    async fn start_mcp_stdio(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        phase: Option<&StartupPhaseTracker>,
    ) -> Result<Self, CuaError> {
        write_private(&launch.state_dir, MANIFEST_FILE, manifest_text)
            .map_err(|e| CuaError::Start(format!("writing the capability manifest: {e}")))?;
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut env = launch.environment_with_extra(std::env::vars(), extra_env);
        #[cfg(target_os = "linux")]
        {
            hydrate_linux_display_env_if_needed(&mut env).await;
            let gnome_major = super::permissions::probe_gnome_shell_major_for_env(&env);
            apply_linux_wayland_env(&mut env, gnome_major);
        }
        let _active_helper = launch
            .helper
            .as_ref()
            .map(|h| ActiveHelperGuard::acquire(Some(h)));
        let hello: std::sync::Arc<std::sync::Mutex<Option<HelperHello>>> = Default::default();
        let overlay_acks: PendingOverlayAcks = Default::default();

        #[cfg(target_os = "macos")]
        let (pid, child_lifecycle, overlay_tx, overlay_tasks, client) = if launch.helper.is_some() {
            let manifest_path = launch.manifest_path();
            let fd_arg = OVERLAY_CHILD_FD.to_string();
            let args: Vec<&std::ffi::OsStr> = vec![
                std::ffi::OsStr::new("--mcp"),
                std::ffi::OsStr::new("--capability-manifest"),
                manifest_path.as_os_str(),
                std::ffi::OsStr::new(OVERLAY_FD_ARG),
                std::ffi::OsStr::new(&fd_arg),
            ];
            let spawned =
                macos_spawn::spawn_helper(&launch.executable, &args, &env, &launch.state_dir)
                    .map_err(|e| {
                        CuaError::Start(format!("{}: {e}", launch.executable.display()))
                    })?;
            let pid = spawned.transport.id();
            let lifecycle = spawned.transport.lifecycle();
            let (overlay_tx, overlay_tasks) =
                attach_overlay_channel(spawned.overlay_host, callbacks, &overlay_acks);
            spawn_stderr_reader(spawned.stderr, hello.clone());
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ().serve(spawned.transport).await.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=metadata: MCP initialize failed: {e}"
                ))
            })?;
            (pid, Some(lifecycle), overlay_tx, overlay_tasks, client)
        } else {
            #[cfg(test)]
            let mut command =
                crate::cua::test_script::tokio_command_for_test_executable(&launch.executable);
            #[cfg(not(test))]
            let mut command = tokio::process::Command::new(&launch.executable);
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
            command
                .args(["mcp", "--direct", "--embedded"])
                .env_clear()
                .envs(env)
                .current_dir(&launch.state_dir)
                .kill_on_drop(true)
                .process_group(0);
            let builder = TokioChildProcess::builder(command).stderr(Stdio::piped());
            let (transport, stderr) = spawn_locked(|| builder.spawn()).map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ().serve(transport).await.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=metadata: MCP initialize failed: {e}"
                ))
            })?;
            (pid, None, None, OverlayTaskGuard(Vec::new()), client)
        };

        #[cfg(all(not(target_os = "macos"), windows))]
        let (pid, overlay_tx, overlay_tasks, client, transport_eof, win_lifecycle) = {
            let mut command = tokio::process::Command::new(&launch.executable);
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
            if launch.helper.is_some() {
                command
                    .arg("--mcp")
                    .arg("--capability-manifest")
                    .arg(launch.manifest_path());
            } else {
                command.args(["mcp", "--direct", "--embedded"]);
            }
            command
                .env_clear()
                .envs(env)
                .current_dir(&launch.state_dir)
                .kill_on_drop(true);
            let builder = TokioChildProcess::builder(command).stderr(Stdio::piped());
            let (transport, stderr) = spawn_locked(|| builder.spawn()).map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            // WL-107: Attach the Windows Job Object immediately after spawn (BEFORE MCP
            // initialize) so a handshake timeout or failure never leaks an orphaned process tree.
            let win_lifecycle = match pid {
                Some(child_pid) => match win_process::WinChildLifecycle::attach_pid(
                    child_pid,
                    std::sync::Arc::new(std::sync::Mutex::new(None)),
                    None,
                ) {
                    Ok(lc) => Some(lc),
                    Err(e) => {
                        drop(transport);
                        return Err(CuaError::Start(format!(
                            "assigning Windows driver to Job Object: {e}"
                        )));
                    }
                },
                None => None,
            };
            let _ = callbacks;
            let (overlay_tx, overlay_tasks) = (None, OverlayTaskGuard(Vec::new()));
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            let (eof, transport_eof) = tokio::sync::watch::channel(false);
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ()
                .serve(EofTransport {
                    inner: transport,
                    eof,
                })
                .await
                .map_err(|e| {
                    if let Some(lc) = win_lifecycle.as_ref() {
                        lc.terminate_job();
                    }
                    CuaError::Start(format!(
                        "startup_phase=metadata: MCP initialize failed: {e}"
                    ))
                })?;
            (
                pid,
                overlay_tx,
                overlay_tasks,
                client,
                transport_eof,
                win_lifecycle,
            )
        };

        #[cfg(all(not(target_os = "macos"), not(windows)))]
        let (pid, overlay_tx, overlay_tasks, client, transport_eof) = {
            let mut command = tokio::process::Command::new(&launch.executable);
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
            if launch.helper.is_some() {
                command
                    .arg("--mcp")
                    .arg("--capability-manifest")
                    .arg(launch.manifest_path());
                #[cfg(unix)]
                command
                    .arg(OVERLAY_FD_ARG)
                    .arg(OVERLAY_CHILD_FD.to_string());
            } else {
                command.args(["mcp", "--direct", "--embedded"]);
            }
            command
                .env_clear()
                .envs(env)
                .current_dir(&launch.state_dir)
                .kill_on_drop(true);
            #[cfg(unix)]
            command.process_group(0);

            #[cfg(unix)]
            let mut overlay_host: Option<std::os::unix::net::UnixStream> = None;
            #[cfg(unix)]
            let mut overlay_child: Option<std::os::unix::net::UnixStream> = None;
            #[cfg(unix)]
            if launch.helper.is_some() {
                let (host_stream, child_stream) = overlay_channel_pair()
                    .map_err(|e| CuaError::Start(format!("overlay channel socketpair: {e}")))?;
                host_stream
                    .set_nonblocking(true)
                    .map_err(|e| CuaError::Start(format!("overlay channel nonblocking: {e}")))?;
                let child_fd = std::os::unix::io::AsRawFd::as_raw_fd(&child_stream);
                // Non-macOS Unix (test-only helper path; real macOS helpers use `macos_spawn`
                // above without `pre_exec`): bind `child_fd` onto fd 3 in the child only so
                // `FD_CLOEXEC` is never cleared in the parent process.
                // SAFETY: pre_exec runs in the forked child before exec; only async-signal-safe
                // libc functions (dup2, fcntl) are invoked.
                unsafe {
                    command.pre_exec(move || {
                        if child_fd != OVERLAY_CHILD_FD
                            && libc::dup2(child_fd, OVERLAY_CHILD_FD) < 0
                        {
                            return Err(std::io::Error::last_os_error());
                        }
                        let flags = libc::fcntl(OVERLAY_CHILD_FD, libc::F_GETFD);
                        if flags < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        if libc::fcntl(OVERLAY_CHILD_FD, libc::F_SETFD, flags & !libc::FD_CLOEXEC)
                            < 0
                        {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                overlay_host = Some(host_stream);
                overlay_child = Some(child_stream);
            }

            let builder = TokioChildProcess::builder(command).stderr(Stdio::piped());
            let spawned = spawn_locked(|| builder.spawn());
            #[cfg(unix)]
            drop(overlay_child);
            let (transport, stderr) = spawned.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            #[cfg(unix)]
            let (overlay_tx, overlay_tasks) = match overlay_host {
                Some(host_stream) => attach_overlay_channel(host_stream, callbacks, &overlay_acks),
                None => (None, OverlayTaskGuard(Vec::new())),
            };
            #[cfg(not(unix))]
            let (overlay_tx, overlay_tasks) = {
                let _ = callbacks;
                (None, OverlayTaskGuard(Vec::new()))
            };
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            let (eof, transport_eof) = tokio::sync::watch::channel(false);
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ()
                .serve(EofTransport {
                    inner: transport,
                    eof,
                })
                .await
                .map_err(|e| {
                    CuaError::Start(format!(
                        "startup_phase=metadata: MCP initialize failed: {e}"
                    ))
                })?;
            (pid, overlay_tx, overlay_tasks, client, transport_eof)
        };

        #[cfg(target_os = "macos")]
        let group = if child_lifecycle.is_some() {
            None
        } else {
            pid.map(ProcessGroup)
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let group = pid.map(ProcessGroup);
        #[cfg(not(unix))]
        let group: Option<ProcessGroup> = None;

        let version = client
            .peer_info()
            .and_then(|info| info.server_info.as_ref().map(|i| i.version.clone()))
            .unwrap_or_default();
        let helper = match &launch.helper {
            None => None,
            Some(app) => {
                let waited = tokio::time::Instant::now() + HELLO_WAIT;
                let seen = loop {
                    let seen = hello.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if seen.is_some() || tokio::time::Instant::now() >= waited {
                        break seen;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                };
                match seen {
                    Some(h) if h.bundle_id == app.bundle_id => {
                        // GOAT 2 never runs an older helper generation (owner 2026-12-05): its
                        // overlay acks lack `ok` (every screenshot fails closed) and it cannot
                        // serve private live frames.
                        if let Err(why) = super::helper::require_goat2_helper_features(&h) {
                            drop(overlay_tasks);
                            let _ = client.cancel().await;
                            return Err(CuaError::Start(why));
                        }
                        Some(h)
                    }
                    other => {
                        drop(overlay_tasks);
                        let _ = client.cancel().await;
                        return Err(CuaError::Start(format!(
                            "the computer use helper did not identify itself as {} ({other:?})",
                            app.bundle_id
                        )));
                    }
                }
            }
        };
        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);
        let driver = Self {
            backend: DriverBackend::McpStdio(client),
            manifest: manifest_text.to_owned(),
            pid,
            version,
            helper,
            abort_tx,
            abort_rx,
            #[cfg(not(target_os = "macos"))]
            transport_eof: Some(transport_eof),
            overlay_tx,
            overlay_seq: std::sync::atomic::AtomicU64::new(0),
            overlay_acks,
            _overlay_tasks: overlay_tasks,
            _group: group,
            #[cfg(target_os = "macos")]
            child_lifecycle,
            #[cfg(windows)]
            win_lifecycle,
            _active_helper,
            shared_session: None,
        };
        if driver.version != pin::DRIVER_VERSION {
            let got = driver.version.clone();
            driver.shutdown().await;
            return Err(CuaError::Version { got });
        }
        Ok(driver)
    }
}

/// Split an MCP tool result into a reply or the driver's own error (cua-driver-sdk
/// normalize_result / refusal_message: `code` or `refusal.code`, `message` or
/// `refusal.message`, else the text), enforcing 25 MiB + PNG/JPEG magic-byte screenshot
/// validation (`DF-408`).
fn reply_from_parts(
    tool: &str,
    content: Value,
    structured: Option<Value>,
    is_error: bool,
) -> Result<ToolReply, CuaError> {
    let items = content.as_array().cloned().unwrap_or_default();
    let mut text_parts: Vec<String> = Vec::new();
    let mut images: Vec<ToolImage> = Vec::new();
    for item in &items {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    text_parts.push(t.to_owned());
                }
            }
            Some("image") => {
                let (Some(mime), Some(data)) = (
                    item.get("mimeType").and_then(Value::as_str),
                    item.get("data").and_then(Value::as_str),
                ) else {
                    text_parts.push(
                        "GOAT withheld a screenshot from this result: its image fields are missing."
                            .to_owned(),
                    );
                    continue;
                };
                if let Some(reason) = withheld_screenshot_reason(mime, data) {
                    text_parts.push(format!(
                        "GOAT withheld a screenshot from this result: {reason}."
                    ));
                    continue;
                }
                images.push(ToolImage {
                    mime_type: mime.to_owned(),
                    data_base64: data.to_owned(),
                });
            }
            _ => {}
        }
    }
    let text = text_parts.join("\n");
    let structured = structured.filter(Value::is_object).map(|mut structured| {
        crate::cua::driver_outcome::normalize_driver_effect(&mut structured);
        structured
    });
    if is_error {
        let field = |key: &str| {
            structured.as_ref().and_then(|s| {
                s.get(key)
                    .and_then(Value::as_str)
                    .or_else(|| s.get("refusal")?.get(key)?.as_str())
                    .map(str::to_owned)
            })
        };
        return Err(CuaError::Tool {
            tool: tool.into(),
            code: field("code"),
            message: field("message").unwrap_or_else(|| text.clone()),
            structured: structured.map(Box::new),
        });
    }
    Ok(ToolReply {
        tool: tool.into(),
        structured,
        text,
        images,
    })
}

/// Publish `text` as `dir`/`name`, readable by this user only (writes to a private temp file and
/// renames): `dir` must be a real directory this user owns (a wider mode is narrowed to 0700, a
/// symlink or someone else's directory is refused), the text goes to a new 0600 file that did not
/// exist before, is synced, and is renamed over `name`, so an existing file, or a symlink planted
/// at `name`, is replaced, never written through.
fn write_private(dir: &Path, name: &str, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.file_type().is_dir() || meta.uid() != me {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} is not a directory this user owns", dir.display()),
            ));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        builder.create(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.file_type().is_dir()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} is a symlink or reparse point", dir.display()),
            ));
        }
    }
    #[cfg(not(any(unix, windows)))]
    builder.create(dir)?;
    let target = dir.join(name);
    let temp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let written = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written.map(|()| target)
}

#[cfg(test)]
mod tests;
