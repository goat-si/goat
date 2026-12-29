//! Bounded NDJSON over private per-user sockets with symlink and peer UID checks.

use goat2_engine_api::vault_fence::HostFolder;
use std::path::Path;
#[cfg(unix)]
use std::sync::OnceLock;
use std::time::Duration;

#[cfg(unix)]
use super::MAX_UDS_LINE_BYTES;
use super::{UdsRequest, UdsResponse};
use crate::protocol::PhoneError;

pub(crate) const SIDECAR_SOCKET_FILE: &str = "daemon.sock";
#[cfg(unix)]
const UNIX_SUN_PATH_LIMIT: usize = 104;

pub(crate) fn make_uid_scoped_socket_dir() -> Result<HostFolder, PhoneError> {
    make_uid_scoped_socket_dir_in(&std::env::temp_dir(), SIDECAR_SOCKET_FILE)
}

fn has_room_for(folder: &Path, name: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        folder.join(name).as_os_str().as_bytes().len() < UNIX_SUN_PATH_LIMIT
    }
    #[cfg(not(unix))]
    {
        let _ = (folder, name);
        true
    }
}

pub(crate) fn make_uid_scoped_socket_dir_in(
    temp_dir: &Path,
    socket_name: &str,
) -> Result<HostFolder, PhoneError> {
    const PREFIX: &str = "g2p-";
    // As long as the names that [HostFolder] gives.
    let is_short = has_room_for(&temp_dir.join(format!("{PREFIX}{:016}", 0)), socket_name);
    let parent = if is_short {
        temp_dir
    } else {
        Path::new("/tmp")
    };
    std::fs::create_dir_all(parent)
        .map_err(|e| PhoneError::Transport(format!("create UDS parent dir: {e}")))?;
    let folder = HostFolder::new_in(parent, PREFIX)
        .map_err(|e| PhoneError::Transport(format!("create UDS runtime dir: {e}")))?;
    if has_room_for(folder.path(), socket_name) {
        Ok(folder)
    } else {
        Err(PhoneError::Transport(
            "UDS socket path exceeds the system's sun_path limit".to_owned(),
        ))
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

/// Peer socket identity observed during a live UDS roundtrip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UdsPeerIdentity {
    #[cfg(unix)]
    pub socket_dev: u64,
    #[cfg(unix)]
    pub socket_ino: u64,
    pub peer_pid: Option<i32>,
}

#[cfg(unix)]
pub(super) async fn uds_roundtrip(
    socket_path: &Path,
    request: &UdsRequest,
    timeout: Duration,
    expected_peer: Option<UdsPeerIdentity>,
) -> Result<(UdsResponse, UdsPeerIdentity), PhoneError> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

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
    let socket_dev = smeta.dev();
    let socket_ino = smeta.ino();
    if let Some(expected) = expected_peer
        && (socket_dev != expected.socket_dev || socket_ino != expected.socket_ino)
    {
        return Err(PhoneError::ControlLocked(
            "UDS sidecar socket identity changed before connect; refusing fail-closed".to_owned(),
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
        let peer_pid = cred.pid();
        let actual_peer = UdsPeerIdentity {
            socket_dev,
            socket_ino,
            peer_pid,
        };
        if let Some(expected) = expected_peer {
            // Recheck socket inode and connected peer PID after connect and before writing.
            let post_meta = std::fs::symlink_metadata(socket_path)
                .map_err(|e| PhoneError::Transport(format!("re-stat UDS socket: {e}")))?;
            if post_meta.file_type().is_symlink()
                || !post_meta.file_type().is_socket()
                || post_meta.dev() != expected.socket_dev
                || post_meta.ino() != expected.socket_ino
                || actual_peer != expected
            {
                return Err(PhoneError::ControlLocked(
                    "UDS sidecar peer identity changed before dispatch; refusing fail-closed"
                        .to_owned(),
                ));
            }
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
        let resp = parse_uds_response(&line)?;
        Ok((resp, actual_peer))
    })
    .await
    .map_err(|_| PhoneError::Transport(UDS_TIMEOUT.to_owned()))?
}

pub(crate) const UDS_TIMEOUT: &str = "UDS sidecar request timed out";

#[cfg(windows)]
pub(super) async fn uds_roundtrip(
    socket_path: &Path,
    request: &UdsRequest,
    timeout: Duration,
    expected_peer: Option<UdsPeerIdentity>,
) -> Result<(UdsResponse, UdsPeerIdentity), PhoneError> {
    super::winpipe::winpipe_roundtrip(socket_path, request, timeout, expected_peer).await
}

#[cfg(not(any(unix, windows)))]
pub(super) async fn uds_roundtrip(
    _socket_path: &Path,
    _request: &UdsRequest,
    _timeout: Duration,
    _expected_peer: Option<UdsPeerIdentity>,
) -> Result<(UdsResponse, UdsPeerIdentity), PhoneError> {
    Err(PhoneError::Unimplemented(
        "sidecar IPC transport requires Unix or Windows".to_owned(),
    ))
}

pub(super) fn map_uds_error(err: Option<super::UdsError>) -> PhoneError {
    let Some(err) = err else {
        return PhoneError::Transport("UDS error response missing error details".to_owned());
    };
    let code = err.code.trim().to_ascii_lowercase();
    if code == "accessibility_busy" && err.dispatched == Some(false) {
        return PhoneError::Busy {
            code,
            reason: err.message,
        };
    }
    // Only an explicit `dispatched: false` proves that the input was not sent.
    if code == "foreground_changed" && err.dispatched == Some(false) {
        return PhoneError::PolicyDenied {
            code,
            reason: err.message,
        };
    }
    if err.dispatched == Some(false) && crate::ios_diagnostics::is_ddi_not_mounted_code(&code) {
        return ddi_not_mounted_error();
    }
    map_normalized_error(code, err.message)
}

fn ddi_not_mounted_error() -> PhoneError {
    PhoneError::PolicyDenied {
        code: crate::ios_diagnostics::DDI_NOT_MOUNTED_CODE.to_owned(),
        reason: crate::ios_diagnostics::DDI_NOT_MOUNTED_REASON.to_owned(),
    }
}

/// Preserve missing Developer Disk Image codes on reads, which cannot send input.
pub(super) fn map_read_uds_error(err: Option<super::UdsError>) -> PhoneError {
    match err {
        Some(e) if crate::ios_diagnostics::is_ddi_not_mounted_code(&e.code) => {
            ddi_not_mounted_error()
        }
        other => map_uds_error(other),
    }
}

/// Apple/CoreSimulator domains safe for `launch_rejected` diagnostics.
const LAUNCH_REJECTION_ALLOWED_DOMAINS: &[&str] = &[
    "FBSOpenApplicationServiceErrorDomain",
    "RBSRequestErrorDomain",
    "NSOSStatusErrorDomain",
    "CoreSimulator.SimError",
    "SimErrorDomain",
];

/// Static categories safe alongside an allowed `launch_rejected` domain.
const LAUNCH_REJECTION_ALLOWED_CATEGORIES: &[&str] = &[
    "bundle_not_launchable",
    "permission_denied",
    "launch_failed",
    "app_not_installed",
    "invalid_bundle_id",
];

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn find_bounded_token(haystack: &str, needle: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let nlen = needle.len();
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let left_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
        let end = idx + nlen;
        let right_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        if left_ok && right_ok {
            return Some(idx);
        }
        start = idx + 1;
    }
    None
}

fn extract_bounded_code(slice: &str) -> Option<i64> {
    let bytes = slice.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        let left_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
        if left_ok && bytes[i..i + 4].eq_ignore_ascii_case(b"code") {
            let mut j = i + 4;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'=' || bytes[j] == b':') {
                j += 1;
                while j < bytes.len() && bytes[j] == b' ' {
                    j += 1;
                }
                let num_start = j;
                if j < bytes.len() && bytes[j] == b'-' {
                    j += 1;
                }
                let digits_start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let digit_count = j - digits_start;
                let right_ok = j == bytes.len() || !is_ident_byte(bytes[j]);
                if (1..=10).contains(&digit_count)
                    && right_ok
                    && let Ok(parsed) = slice[num_start..j].parse::<i64>()
                {
                    return Some(parsed);
                }
            }
        }
        i += 1;
    }
    None
}

/// Return only an allowed domain, optional static category and numeric code. Without that domain
/// return `None`. Never expose stderr, paths or bundle diagnostics.
pub fn sanitize_launch_rejection_detail(message: &str) -> Option<String> {
    let (domain_idx, domain) = LAUNCH_REJECTION_ALLOWED_DOMAINS
        .iter()
        .filter_map(|&d| find_bounded_token(message, d).map(|idx| (idx, d)))
        .min_by_key(|(idx, _)| *idx)?;
    let category = LAUNCH_REJECTION_ALLOWED_CATEGORIES
        .iter()
        .copied()
        .find(|&cat| find_bounded_token(message, cat).is_some());
    let after_domain = &message[domain_idx + domain.len()..];
    let code =
        extract_bounded_code(after_domain).or_else(|| extract_bounded_code(&message[..domain_idx]));

    let parens = match code {
        Some(c) => format!("({domain}, code={c})"),
        None => format!("({domain})"),
    };
    Some(match category {
        Some(cat) => format!("{cat} {parens}"),
        None => parens,
    })
}

/// Without an allowed domain, return only `"application launch rejected"`.
pub fn sanitize_launch_rejection_reason(message: &str) -> String {
    match sanitize_launch_rejection_detail(message) {
        Some(detail) => format!("application launch rejected: {detail}"),
        None => "application launch rejected".to_owned(),
    }
}

fn map_normalized_error(code: String, message: String) -> PhoneError {
    match code.as_str() {
        "unimplemented" | "method_not_found" => PhoneError::Unimplemented(message),
        "device_not_found" => PhoneError::DeviceNotFound(message),
        "invalid_argument" => PhoneError::InvalidArgument(message),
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
        | "wait_auth_pending" => PhoneError::ControlLocked(message),
        "policy_denied"
        | "blocked_bundle"
        | "hard_denied_app"
        | "secure_field_requires_fill_secret"
        | "secure_element_blocked"
        | "target_covered"
        | "target_disabled"
        | "control_disabled"
        | "active_call_in_progress"
        | "incoming_call_active"
        | "operation_id_conflict"
        | "ambiguous_selector"
        | "no_focused_field"
        | "sensitive_window_visible"
        | "recents_sensitive_preview"
        | "sensitive_notification_shade"
        | "secure_overlay_detected"
        | "surface_metadata_invalid"
        | "operator_only"
        | "background_hid_unavailable"
        | "secret_handle_required" => PhoneError::PolicyDenied {
            code,
            reason: message,
        },
        "input_injector_busy" => PhoneError::Busy {
            code,
            reason: message,
        },
        "input_injector_unavailable" => PhoneError::PolicyDenied {
            code,
            reason: message,
        },
        // Only reads or explicit non-dispatch prove contention had no side effects.
        "accessibility_busy" => PhoneError::Transport(format!("{code}: {message}")),
        "launch_rejected" => PhoneError::PolicyDenied {
            code: "launch_rejected".to_owned(),
            reason: sanitize_launch_rejection_reason(&message),
        },
        "tainted_session" => PhoneError::TaintedSession {
            call_id: 0,
            reason: message,
        },
        "stale_snapshot" | "no_active_snapshot" | "element_not_found" | "stale_reference" => {
            PhoneError::StaleSnapshot {
                expected: "fresh".to_owned(),
                got: message,
            }
        }
        "secret_not_found" => PhoneError::SecretNotFound(message),
        "secret_unavailable" => PhoneError::SecretUnavailable(message),
        _ => match crate::refusal::normalized_busy_code(&code) {
            Some(busy) => PhoneError::Busy {
                code: busy.to_owned(),
                reason: message,
            },
            None => PhoneError::Transport(format!("{code}: {message}")),
        },
    }
}

/// Preserve known observe refusals as `PolicyDenied` (`NotSent`). Mutations use [map_uds_error] so
/// unverified errors taint as transport failures with unknown effect.
pub(super) fn map_observe_uds_error(err: Option<super::UdsError>) -> PhoneError {
    let Some(err) = err else {
        return map_uds_error(None);
    };
    let code = err.code.trim().to_ascii_lowercase();
    let base_message = err
        .message
        .split(" [diagnostics:")
        .next()
        .unwrap_or(&err.message);
    if crate::ios_diagnostics::is_developer_mode_disabled_error(&code, base_message) {
        return PhoneError::PolicyDenied {
            code: crate::ios_diagnostics::DEVELOPER_MODE_DISABLED_CODE.to_owned(),
            reason: crate::ios_diagnostics::DEVELOPER_MODE_REMEDIATION.to_owned(),
        };
    }
    if crate::ios_diagnostics::is_ddi_not_mounted_code(&code) {
        return ddi_not_mounted_error();
    }
    match code.as_str() {
        "accessibility_busy"
        | "ax_timeout"
        | "dex_not_bundled"
        | "screenshot_consent"
        | "window_not_ready"
        | "foreground_app_unknown"
        | "foreground_unknown"
        | "foreground_changed"
        | "secure_screen_detected"
        | "secure_screen_active"
        | "secure_element_blocked"
        | "coord_space_uncalibrated"
        | "window_offscreen_transition"
        | "uiautomation_connect_failed"
        | "app_unresponsive"
        | "developer_mode_required"
        | "device_locked"
        | "device_lock_state_unknown"
        | "hid_unavailable"
        | "tunnel_unavailable"
        | "accessibility_unavailable"
        | "screen_capture_unavailable"
        | "client_disconnected" => PhoneError::PolicyDenied {
            code,
            reason: err.message,
        },
        "stale_observation" => PhoneError::StaleSnapshot {
            expected: "fresh".to_owned(),
            got: err.message,
        },
        _ => map_normalized_error(code, err.message),
    }
}

/// Only prepare, commit and individual secret-fill actions preserve secure-target codes and map
/// stale snapshots and scope mismatches. Unknown batch or tap failures remain transport errors with
/// unknown effect and taint.
pub(super) fn map_fill_uds_error(err: Option<super::UdsError>) -> PhoneError {
    let Some(err) = err else {
        return map_uds_error(None);
    };
    match err.code.as_str() {
        "STALE_OBSERVATION" | "stale_observation" => PhoneError::StaleSnapshot {
            expected: "fresh".to_owned(),
            got: err.message,
        },
        // The sidecar names neither the handle nor the bundle; the code is what the cell sees.
        "secret_scope_mismatch" => PhoneError::SecretScopeMismatch {
            handle: String::new(),
            bundle: String::new(),
        },
        code if crate::refusal::secure_fill_refusal_code(code).is_some() => {
            PhoneError::PolicyDenied {
                code: err.code,
                reason: err.message,
            }
        }
        _ => map_uds_error(Some(err)),
    }
}

pub(super) fn uds_err_to_lock_denied(
    device_id: &str,
    err: Option<super::UdsError>,
) -> crate::guards::ControlLockDenied {
    use crate::guards::ControlLockDenied;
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
        "owner_mismatch" => ControlLockDenied::OwnerMismatch {
            device_id: device_id.to_owned(),
        },
        "stale_control_epoch" => ControlLockDenied::StaleControlEpoch {
            device_id: device_id.to_owned(),
            expected: 0,
            current: 0,
        },
        "invalid_argument" => ControlLockDenied::InvalidOwner,
        _ => ControlLockDenied::ReadOnly {
            device_id: device_id.to_owned(),
        },
    }
}

pub(super) fn phone_err_to_lock_denied(
    device_id: &str,
    err: PhoneError,
) -> crate::guards::ControlLockDenied {
    use crate::guards::ControlLockDenied;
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
        PhoneError::ControlLocked(msg) => {
            // Ignore appended diagnostics whose JSON keys could mimic a lock denial.
            let base = msg.split(" [diagnostics:").next().unwrap_or(&msg);
            let lower = base.to_ascii_lowercase();
            if lower.contains("pause") || lower.contains("emergency") || lower.contains("curtain") {
                ControlLockDenied::Paused {
                    device_id: device_id.to_owned(),
                }
            } else if lower.contains("already") || lower.contains("held") {
                ControlLockDenied::AlreadyHeld {
                    device_id: device_id.to_owned(),
                }
            } else if lower.contains("owner") {
                ControlLockDenied::OwnerMismatch {
                    device_id: device_id.to_owned(),
                }
            } else {
                ControlLockDenied::ReadOnly {
                    device_id: device_id.to_owned(),
                }
            }
        }
        PhoneError::InvalidArgument(_) => ControlLockDenied::InvalidOwner,
        _ => ControlLockDenied::ReadOnly {
            device_id: device_id.to_owned(),
        },
    }
}

pub(super) async fn wait_for_sidecar_ready(
    child: &mut tokio::process::Child,
    socket_path: &Path,
    stderr_drain: &mut Option<tokio::task::JoinHandle<()>>,
    stderr_ring: &super::StderrRingBuffer,
) -> Result<(), PhoneError> {
    use crate::sidecar_failure::{
        SidecarFailure, SidecarFailureKind::Launch, classify_exit_before_ready,
    };
    use tokio::io::{AsyncBufReadExt, BufReader};
    let Some(stdout) = child.stdout.take() else {
        return Err(PhoneError::Transport(
            "sidecar stdout pipe unavailable".to_owned(),
        ));
    };
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    // Startup failures precede dispatch and need the sidecar marker (#5820).
    match tokio::time::timeout(super::SIDECAR_START_TIMEOUT, reader.read_line(&mut line)).await {
        Ok(Ok(0)) => {
            // Reap and drain stderr briefly to retain loader ABI diagnostics.
            let waited = tokio::time::timeout(std::time::Duration::from_millis(500), child.wait());
            let exit_status = waited.await.ok().and_then(Result::ok);
            if let Some(drain) = stderr_drain.as_mut()
                && tokio::time::timeout(std::time::Duration::from_millis(100), drain)
                    .await
                    .is_ok()
            {
                *stderr_drain = None;
            }
            let tail = stderr_ring.snapshot();
            let failure = match exit_status {
                Some(status) => classify_exit_before_ready(&tail, status.code()),
                None => {
                    let classified = crate::sidecar_failure::classify_exit(&tail, None);
                    if classified.kind == crate::sidecar_failure::SidecarFailureKind::HostAbi {
                        classified
                    } else {
                        SidecarFailure::new(Launch, "exited_before_ready")
                    }
                }
            };
            Err(failure.into_phone_error())
        }
        Ok(Ok(_)) => {
            #[cfg(windows)]
            {
                let _ = socket_path;
                Ok(())
            }
            #[cfg(not(windows))]
            {
                if std::fs::symlink_metadata(socket_path).is_ok() {
                    Ok(())
                } else {
                    Err(SidecarFailure::new(Launch, "ready_without_socket").into_phone_error())
                }
            }
        }
        Ok(Err(_)) => Err(SidecarFailure::new(Launch, "readiness_read_failed").into_phone_error()),
        Err(_) => Err(SidecarFailure::new(Launch, "readiness_timed_out").into_phone_error()),
    }
}

#[path = "uds_diagnostics.rs"]
mod diagnostics;

pub(super) use diagnostics::parse_uds_response;

#[cfg(test)]
#[path = "uds_tests.rs"]
mod tests;
