//! Unix domain socket plumbing for the `agent-iphone` sidecar: the private per-user runtime
//! directory that holds the socket, the effective-UID probe, and the bounded NDJSON round trip
//! with its non-symlink and `peer_cred()` checks.

use std::path::{Path, PathBuf};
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
            // Re-stat socket path after connect and compare both inode and connected peer PID
            // strictly BEFORE writing a single byte to the socket.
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
        let resp = serde_json::from_slice::<UdsResponse>(&line)
            .map_err(|e| PhoneError::Transport(format!("malformed UDS JSON response: {e}")))?;
        Ok((resp, actual_peer))
    })
    .await
    .map_err(|_| PhoneError::Transport(UDS_TIMEOUT.to_owned()))?
}

/// The transport error of a sidecar request that did not answer within its bound.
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
    map_normalized_error(code, err.message)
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
        | "operation_id_conflict"
        | "ambiguous_selector"
        | "no_focused_field"
        | "sensitive_window_visible"
        | "recents_sensitive_preview"
        | "sensitive_notification_shade"
        | "secure_overlay_detected"
        | "surface_metadata_invalid" => PhoneError::PolicyDenied {
            code,
            reason: message,
        },
        // Only a read can establish that accessibility contention had no side effects.
        "accessibility_busy" => PhoneError::Transport(format!("{code}: {message}")),
        "launch_rejected" => PhoneError::PolicyDenied {
            code: "launch_rejected".to_owned(),
            reason: "application launch rejected".to_owned(),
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

/// [map_uds_error] for read-only `observe` RPCs. Known observation refusals are preserved as
/// `PhoneError::PolicyDenied` (`NotSent`), while mutating RPCs remain on [map_uds_error] so
/// unverified errors fail closed as `PhoneError::Transport` (`Effect::Unknown`, tainted).
pub(super) fn map_observe_uds_error(err: Option<super::UdsError>) -> PhoneError {
    let Some(err) = err else {
        return map_uds_error(None);
    };
    let code = err.code.trim().to_ascii_lowercase();
    if crate::ios_diagnostics::is_developer_mode_disabled_error(&code, &err.message) {
        return PhoneError::PolicyDenied {
            code: crate::ios_diagnostics::DEVELOPER_MODE_DISABLED_CODE.to_owned(),
            reason: crate::ios_diagnostics::DEVELOPER_MODE_REMEDIATION.to_owned(),
        };
    }
    match code.as_str() {
        "accessibility_busy"
        | "dex_not_bundled"
        | "screenshot_consent"
        | "window_not_ready"
        | "foreground_app_unknown"
        | "foreground_changed"
        | "secure_screen_detected"
        | "secure_element_blocked"
        | "coord_space_uncalibrated"
        | "window_offscreen_transition"
        | "uiautomation_connect_failed" => PhoneError::PolicyDenied {
            code,
            reason: err.message,
        },
        _ => map_normalized_error(code, err.message),
    }
}

/// [map_uds_error] for the secret-fill RPCs (prepare_fill_secret, commit_fill_secret and an act
/// carrying a fill_secret command), which also answer the fill's own refusals: a secure-target
/// refusal keeps its code, a stale observation is a stale snapshot, and a secret bound elsewhere is
/// a scope mismatch. Other RPCs keep the generic mapping, so a batch or tap error the host does not
/// know stays a transport error (unknown effect, tainted).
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
            let lower = msg.to_ascii_lowercase();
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
    // Every failure here happens before the first request is written, so it carries the
    // pre-dispatch sidecar marker (#5820).
    match tokio::time::timeout(super::SIDECAR_START_TIMEOUT, reader.read_line(&mut line)).await {
        Ok(Ok(0)) => {
            // stdout closed: reap the exiting child and drain its stderr briefly so loader ABI
            // diagnostics (e.g. missing GLIBC_2.39) are preserved as `HostAbi`.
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

#[cfg(test)]
mod tests {
    use super::{map_observe_uds_error, map_uds_error};
    use crate::protocol::PhoneError;
    use crate::sidecar::UdsError;

    #[test]
    fn mixed_case_accessibility_busy_only_proves_nothing_sent_on_reads() {
        let error = || {
            Some(UdsError {
                code: " Accessibility_Busy ".into(),
                message: "occupied".into(),
            })
        };
        let write = map_uds_error(error());
        assert!(matches!(write, PhoneError::Transport(_)), "{write:?}");
        assert_eq!(
            crate::adapter_helpers::sidecar_error_receipt("act", &write, true).effect,
            crate::ActionEffect::Unknown
        );
        let read = map_observe_uds_error(error());
        assert!(
            matches!(&read, PhoneError::PolicyDenied { code, .. } if code == "accessibility_busy")
        );
        assert_eq!(
            crate::adapter_helpers::sidecar_error_receipt("observe", &read, false).effect,
            crate::ActionEffect::NotSent
        );
    }

    #[test]
    fn android_observe_refusals_map_to_policy_denied_only_for_observe_rpcs() {
        for (code, message) in [
            ("accessibility_busy", "occupied"),
            ("dex_not_bundled", "missing helper"),
            ("screenshot_consent", "consent needed"),
            ("window_not_ready", "waiting for window"),
            ("foreground_app_unknown", "unknown app"),
            ("foreground_changed", "new app"),
            ("secure_screen_detected", "secure screen"),
            ("secure_element_blocked", "secure field"),
            ("coord_space_uncalibrated", "missing screenshot"),
            ("window_offscreen_transition", "window animating offscreen"),
            (
                "uiautomation_connect_failed",
                "UiAutomation failed to connect",
            ),
        ] {
            let observe_err = map_observe_uds_error(Some(UdsError {
                code: code.to_owned(),
                message: message.to_owned(),
            }));
            assert!(
                matches!(
                    &observe_err,
                    PhoneError::PolicyDenied {
                        code: mapped_code,
                        reason,
                    } if mapped_code == code && reason == message
                ),
                "expected observe PolicyDenied for {code}, got {observe_err:?}"
            );

            let read =
                crate::adapter_helpers::sidecar_error_receipt("observe", &observe_err, false);
            assert_eq!(read.effect, crate::ActionEffect::NotSent);
            assert!(read.nothing_sent);
            assert_eq!(crate::refusal::policy_denied_code(code), code);
            assert!(crate::recovery_next_step(code).is_some(), "{code}");

            // Mutating RPCs use map_uds_error and MUST fail closed as Transport (tainted/Unknown).
            let mutating_err = map_uds_error(Some(UdsError {
                code: code.to_owned(),
                message: message.to_owned(),
            }));
            let write = crate::adapter_helpers::sidecar_error_receipt("act", &mutating_err, true);
            assert_eq!(write.effect, crate::ActionEffect::Unknown);
            assert!(!write.nothing_sent);
            assert!(
                matches!(mutating_err, PhoneError::Transport(_)),
                "mutating map_uds_error must keep {code} fail-closed as Transport, got {mutating_err:?}"
            );
        }

        assert!(
            crate::recovery_next_step("accessibility_busy")
                .unwrap()
                .contains("phone.observe()")
        );

        let unknown_observe = map_observe_uds_error(Some(UdsError {
            code: "unexpected_driver_fault".to_owned(),
            message: "socket reset".to_owned(),
        }));
        assert!(
            matches!(unknown_observe, PhoneError::Transport(_)),
            "unknown UDS error codes must remain Transport even on observe, got {unknown_observe:?}"
        );
    }

    #[test]
    fn observe_developer_mode_disabled_maps_to_actionable_policy_denied_while_writes_fail_closed() {
        for (code, msg) in [
            ("developer_mode_disabled", "Developer Mode is off"),
            ("ios.devmode.disabled", "Developer Mode is disabled"),
            (
                "transport_error",
                "Developer mode is not enabled on device (kAMDMobileImageMounterDiskImageRestricted, CoreDeviceError 12040)",
            ),
            (
                "mount_failed",
                "CoreDeviceError 12040: disk image restricted",
            ),
        ] {
            let read_err = map_observe_uds_error(Some(UdsError {
                code: code.to_owned(),
                message: msg.to_owned(),
            }));
            assert!(
                matches!(
                    &read_err,
                    PhoneError::PolicyDenied { code, .. } if code == "developer_mode_disabled"
                ),
                "expected developer_mode_disabled on observe for ({code}, {msg}), got {read_err:?}"
            );
            let write_err = map_uds_error(Some(UdsError {
                code: code.to_owned(),
                message: msg.to_owned(),
            }));
            assert!(
                matches!(write_err, PhoneError::Transport(_)),
                "mutating RPC must stay Transport for ({code}, {msg}), got {write_err:?}"
            );
        }
    }
}
