//! Windows Named Pipe (`\\.\pipe\...`) client transport and cross-platform pipe naming helpers
//! matching `agent-iphone`'s sidecar IPC contract.

use std::io::ErrorKind;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::protocol::PhoneError;

/// Canonical Windows Named Pipe namespace prefix.
pub const WINDOWS_PIPE_PREFIX: &str = r"\\.\pipe\";

/// Win32 `ERROR_FILE_NOT_FOUND` (2): named pipe server is not running.
pub const WIN32_ERROR_FILE_NOT_FOUND: i32 = 2;

/// Win32 `ERROR_ACCESS_DENIED` (5): first pipe instance already owned or access denied.
pub const WIN32_ERROR_ACCESS_DENIED: i32 = 5;

/// Win32 `ERROR_ALREADY_EXISTS` (183): named pipe already exists.
pub const WIN32_ERROR_ALREADY_EXISTS: i32 = 183;

/// Win32 `ERROR_PIPE_BUSY` (231): all pipe instances are momentarily busy; retry with backoff.
pub const WIN32_ERROR_PIPE_BUSY: i32 = 231;

/// Maximum length of a Windows Named Pipe path accepted by this module.
const MAX_WINDOWS_PIPE_NAME_LEN: usize = 256;

/// Derives a deterministic local Windows Named Pipe path (`\\.\pipe\agent-iphone-<hash24>`) from
/// `socket_path`, or validates and normalizes an explicit `\\.\pipe\<name>` path directly.
pub fn derive_windows_pipe_name(socket_path: &Path) -> Result<String, PhoneError> {
    let raw = socket_path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PhoneError::InvalidArgument(
            "IPC socket/pipe path must not be empty".to_owned(),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(PhoneError::InvalidArgument(
            "IPC socket/pipe path must not contain control characters".to_owned(),
        ));
    }

    if trimmed.len() >= WINDOWS_PIPE_PREFIX.len()
        && trimmed[..WINDOWS_PIPE_PREFIX.len()].eq_ignore_ascii_case(WINDOWS_PIPE_PREFIX)
    {
        let suffix = &trimmed[WINDOWS_PIPE_PREFIX.len()..];
        if suffix.is_empty() || suffix.contains('\\') || suffix.contains('/') {
            return Err(PhoneError::InvalidArgument(
                "invalid Windows named pipe name: expected '\\\\.\\pipe\\<name>'".to_owned(),
            ));
        }
        let normalized = format!("{WINDOWS_PIPE_PREFIX}{suffix}");
        if normalized.len() > MAX_WINDOWS_PIPE_NAME_LEN {
            return Err(PhoneError::InvalidArgument(
                "Windows named pipe name exceeds 256 characters".to_owned(),
            ));
        }
        return Ok(normalized);
    }

    // Normalize path separators and case deterministically so equivalent paths map to the same
    // sidecar pipe name.
    let normalized_key = trimmed.replace('/', "\\").to_ascii_lowercase();
    let mut hasher = Sha256::new();
    hasher.update(b"agent-iphone-winpipe-v1\0");
    hasher.update(normalized_key.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(24);
    for b in &digest[..12] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{WINDOWS_PIPE_PREFIX}agent-iphone-{hex}"))
}

/// Returns `true` when `err` represents Win32 `ERROR_PIPE_BUSY (231)`.
pub fn is_windows_pipe_busy(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(WIN32_ERROR_PIPE_BUSY)
}

/// Classifies a Windows Named Pipe I/O error into a structured [`PhoneError`].
pub fn classify_windows_pipe_error(
    raw_os_error: Option<i32>,
    kind: ErrorKind,
    op: &str,
) -> PhoneError {
    match raw_os_error {
        Some(WIN32_ERROR_ACCESS_DENIED) | Some(WIN32_ERROR_ALREADY_EXISTS) => {
            PhoneError::ControlLocked(format!("sidecar named pipe access denied during {op}"))
        }
        Some(WIN32_ERROR_FILE_NOT_FOUND) => PhoneError::Transport(format!(
            "sidecar named pipe not found during {op} (ERROR_FILE_NOT_FOUND)"
        )),
        Some(WIN32_ERROR_PIPE_BUSY) => PhoneError::Busy {
            code: "device_busy".to_owned(),
            reason: format!("sidecar named pipe busy during {op} (ERROR_PIPE_BUSY)"),
        },
        _ => match kind {
            ErrorKind::PermissionDenied | ErrorKind::AlreadyExists => {
                PhoneError::ControlLocked(format!("sidecar named pipe access denied during {op}"))
            }
            ErrorKind::NotFound => {
                PhoneError::Transport(format!("sidecar named pipe not found during {op}"))
            }
            other => PhoneError::Transport(format!("Windows named pipe {op} failed ({other:?})")),
        },
    }
}

/// Validates a Windows Named Pipe server process ID against an optional expected peer identity.
/// Fails closed whenever the server PID is missing/zero/out-of-range or mismatches `expected_peer`.
#[cfg(any(windows, test))]
pub(crate) fn verify_windows_peer_identity(
    actual_pid: Option<u32>,
    expected_peer: Option<super::uds::UdsPeerIdentity>,
) -> Result<super::uds::UdsPeerIdentity, PhoneError> {
    let Some(pid) = actual_pid
        .filter(|&pid| pid != 0)
        .and_then(|pid| i32::try_from(pid).ok())
    else {
        return Err(PhoneError::ControlLocked(
            "failed to verify Windows named pipe sidecar server process ID".to_owned(),
        ));
    };
    let actual = super::uds::UdsPeerIdentity {
        #[cfg(unix)]
        socket_dev: 0,
        #[cfg(unix)]
        socket_ino: 0,
        peer_pid: Some(pid),
    };
    if let Some(expected) = expected_peer
        && expected != actual
    {
        return Err(PhoneError::ControlLocked(
            "sidecar daemon identity changed before dispatch; retry".to_owned(),
        ));
    }
    Ok(actual)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn named_pipe_server_pid(
    client: &tokio::net::windows::named_pipe::NamedPipeClient,
) -> Result<u32, PhoneError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;

    let mut server_pid: u32 = 0;
    let handle = client.as_raw_handle() as HANDLE;
    // SAFETY: `handle` is an active NamedPipeClient handle borrowed from `client`.
    if unsafe { GetNamedPipeServerProcessId(handle, &mut server_pid) } == 0 || server_pid == 0 {
        return Err(PhoneError::ControlLocked(
            "failed to verify Windows named pipe sidecar server process ID".to_owned(),
        ));
    }
    Ok(server_pid)
}

#[cfg(windows)]
pub(super) async fn winpipe_roundtrip(
    socket_path: &Path,
    request: &super::UdsRequest,
    timeout: std::time::Duration,
    expected_peer: Option<super::uds::UdsPeerIdentity>,
) -> Result<(super::UdsResponse, super::uds::UdsPeerIdentity), PhoneError> {
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::ClientOptions;

    let pipe_name = derive_windows_pipe_name(socket_path)?;
    let mut payload = serde_json::to_vec(request)
        .map_err(|e| PhoneError::InvalidArgument(format!("serialize named pipe request: {e}")))?;
    payload.push(b'\n');
    if payload.len() > super::MAX_UDS_LINE_BYTES {
        return Err(PhoneError::InvalidArgument(
            "named pipe request exceeds 8 MiB line limit".to_owned(),
        ));
    }

    tokio::time::timeout(timeout, async move {
        let mut backoff = Duration::from_millis(5);
        let client = loop {
            match ClientOptions::new().open(&pipe_name) {
                Ok(c) => break c,
                Err(err) if is_windows_pipe_busy(&err) => {
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_millis(100));
                }
                Err(err) => {
                    return Err(classify_windows_pipe_error(
                        err.raw_os_error(),
                        err.kind(),
                        "connect",
                    ));
                }
            }
        };

        let server_pid = named_pipe_server_pid(&client)?;
        let actual_peer = verify_windows_peer_identity(Some(server_pid), expected_peer)?;

        let (read_half, mut write_half) = tokio::io::split(client);
        write_half
            .write_all(&payload)
            .await
            .map_err(|e| classify_windows_pipe_error(e.raw_os_error(), e.kind(), "write"))?;
        write_half
            .flush()
            .await
            .map_err(|e| classify_windows_pipe_error(e.raw_os_error(), e.kind(), "flush"))?;

        let mut reader = BufReader::new(read_half.take((super::MAX_UDS_LINE_BYTES + 1) as u64));
        let mut line = Vec::new();
        let n = reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| classify_windows_pipe_error(e.raw_os_error(), e.kind(), "read"))?;
        if n == 0 {
            return Err(PhoneError::Transport(
                "Windows named pipe sidecar closed connection before responding".to_owned(),
            ));
        }
        if line.len() > super::MAX_UDS_LINE_BYTES || !line.ends_with(b"\n") {
            return Err(PhoneError::Transport(
                "Windows named pipe sidecar response exceeded 8 MiB line limit".to_owned(),
            ));
        }
        let resp = serde_json::from_slice::<super::UdsResponse>(&line).map_err(|e| {
            PhoneError::Transport(format!("malformed Windows named pipe JSON response: {e}"))
        })?;
        Ok((resp, actual_peer))
    })
    .await
    .map_err(|_| PhoneError::Transport("Windows named pipe sidecar request timed out".to_owned()))?
}
