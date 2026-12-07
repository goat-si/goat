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

#[cfg(unix)]
pub(super) async fn uds_roundtrip(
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
pub(super) async fn uds_roundtrip(
    _socket_path: &Path,
    _request: &UdsRequest,
    _timeout: Duration,
) -> Result<UdsResponse, PhoneError> {
    Err(PhoneError::Unimplemented(
        "UDS sidecar transport requires a Unix host".to_owned(),
    ))
}
