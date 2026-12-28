//! Unix domain socket transport to the Desktop shell's macOS passkey bridge.

use super::*;
use crate::peer_check::{PeerChecks, peer_uid};

/// Bounded timeout for non-blocking async Unix socket liveness probes.
#[cfg(unix)]
pub(super) const SOCKET_PROBE_TIMEOUT: Duration = Duration::from_millis(250);

/// Concrete macOS passkey bridge communicating with the Desktop shell's local Unix domain socket
/// (`GOAT2_PASSKEY_BRIDGE_SOCKET`) using newline-delimited JSON authenticated by a per-session
/// bearer token (`GOAT2_PASSKEY_BRIDGE_TOKEN`).
#[cfg(unix)]
#[derive(Clone)]
pub struct UnixSocketMacPasskeyBridge {
    socket_path: Option<PathBuf>,
    pub(super) auth_token: Option<String>,
    max_response_bytes: usize,
}

#[cfg(unix)]
impl fmt::Debug for UnixSocketMacPasskeyBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnixSocketMacPasskeyBridge")
            .field("configured", &self.socket_path.is_some())
            .field("has_auth_token", &self.auth_token.is_some())
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

#[cfg(unix)]
impl UnixSocketMacPasskeyBridge {
    /// Create a bridge targeting an explicit local Unix domain socket path and optional bearer token.
    pub fn new(socket_path: PathBuf, auth_token: Option<String>) -> Self {
        let normalized_token = auth_token
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty());
        Self {
            socket_path: Some(socket_path),
            auth_token: normalized_token,
            max_response_bytes: MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
        }
    }

    /// Create an unconfigured Unix-socket bridge that fails closed until configured.
    pub fn unconfigured() -> Self {
        Self {
            socket_path: None,
            auth_token: None,
            max_response_bytes: MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
        }
    }

    /// Read socket path and optional bearer token from the startup-captured environment (if
    /// [`capture_and_scrub_passkey_bridge_env`] ran), falling back to `GOAT2_PASSKEY_BRIDGE_SOCKET`
    /// and `GOAT2_PASSKEY_BRIDGE_TOKEN` for standalone library callers and tests.
    pub fn from_env() -> Self {
        if let Some(captured) = CAPTURED_PASSKEY_BRIDGE_ENV.get() {
            return Self {
                socket_path: captured.socket_path.clone(),
                auth_token: captured.auth_token.clone(),
                max_response_bytes: MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
            };
        }
        Self::from_env_lookup(|name| std::env::var(name).ok())
    }

    /// Testable constructor using an injectable environment lookup function.
    pub fn from_env_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let captured = parse_passkey_bridge_env(lookup);
        Self {
            socket_path: captured.socket_path,
            auth_token: captured.auth_token,
            max_response_bytes: MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
        }
    }

    /// Override the maximum accepted wire response frame size in bytes.
    pub fn with_max_response_bytes(mut self, max_bytes: usize) -> Self {
        self.max_response_bytes = max_bytes.max(1);
        self
    }

    /// Configured socket path, if any.
    pub fn socket_path(&self) -> Option<&Path> {
        self.socket_path.as_deref()
    }

    // discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
    #[allow(clippy::result_large_err)]
    fn verify_socket_security(path: &Path) -> Result<(), PasskeyError> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};

        let meta =
            std::fs::symlink_metadata(path).map_err(|_| PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket is missing or inaccessible".to_owned(),
            })?;
        if !meta.file_type().is_socket() {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge path is not a Unix domain socket".to_owned(),
            });
        }
        let current_uid = unsafe { libc::geteuid() };
        if meta.uid() != current_uid {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket is not owned by the current user".to_owned(),
            });
        }
        let mode = meta.mode() & 0o777;
        if (mode & 0o077) != 0 {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket has unsafe group or world permissions"
                    .to_owned(),
            });
        }
        Ok(())
    }

    /// Non-blocking `AF_UNIX` `connect(2)` probe using `O_NONBLOCK` so a stalled peer or full
    /// listen backlog never blocks the caller thread.
    fn connect_unix_nonblocking(path: &Path) -> std::io::Result<()> {
        use std::os::unix::ffi::OsStrExt;

        struct FdGuard(libc::c_int);
        impl Drop for FdGuard {
            fn drop(&mut self) {
                // SAFETY: `self.0` is an open file descriptor owned exclusively by `FdGuard`.
                unsafe {
                    libc::close(self.0);
                }
            }
        }

        let path_bytes = path.as_os_str().as_bytes();
        // SAFETY: `sockaddr_un` is a plain C struct where all-zero is valid.
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if path_bytes.is_empty()
            || path_bytes.contains(&0)
            || path_bytes.len() >= addr.sun_path.len()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid unix socket path",
            ));
        }

        // SAFETY: creating an AF_UNIX stream socket takes no pointers.
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let _guard = FdGuard(fd);

        // SAFETY: `fd` is a valid open socket owned by `_guard`.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: setting `O_NONBLOCK` before `connect(2)` guarantees the call returns immediately.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: best-effort `FD_CLOEXEC` so the short-lived probe fd cannot leak across exec.
        let _ = unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };

        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (dst, &src) in addr.sun_path.iter_mut().zip(path_bytes.iter()) {
            *dst = src as libc::c_char;
        }
        let sun_path_offset = std::mem::offset_of!(libc::sockaddr_un, sun_path);
        let addr_len = (sun_path_offset + path_bytes.len() + 1) as libc::socklen_t;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        ))]
        {
            addr.sun_len = addr_len as u8;
        }

        // SAFETY: `addr` is initialized with `addr_len` bytes covering `sun_family` and NUL-terminated `sun_path`.
        let rc = unsafe { libc::connect(fd, (&raw const addr).cast::<libc::sockaddr>(), addr_len) };
        if rc == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EINPROGRESS)
            || err.kind() == std::io::ErrorKind::WouldBlock
        {
            return Ok(());
        }
        Err(err)
    }

    fn probe_socket_live(path: &Path) -> bool {
        if Self::verify_socket_security(path).is_err() {
            return false;
        }
        Self::connect_unix_nonblocking(path).is_ok()
    }

    // discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
    #[allow(clippy::result_large_err)]
    pub(super) async fn verify_socket_security_async(
        checks: &PeerChecks,
        path: PathBuf,
    ) -> Result<(), PasskeyError> {
        checks
            .run(move || Self::verify_socket_security(&path))
            .await
            .map_err(|_| PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket security check did not finish".to_owned(),
            })?
    }

    /// Checks the connected peer on a duplicate of the descriptor: the check may outlive this call, and then it must not
    /// look at a descriptor that was closed and reused.
    // discipline-allow: suppression-reason PasskeyError is the shared error type of this file.
    #[allow(clippy::result_large_err)]
    pub(super) async fn verify_peer(
        checks: &PeerChecks,
        stream: &tokio::net::UnixStream,
    ) -> Result<(), PasskeyError> {
        use std::os::fd::AsFd as _;

        let unverified = || PasskeyError::BridgeUnavailable {
            detail: "could not verify macOS passkey bridge peer credentials".to_owned(),
        };
        let socket = stream
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| unverified())?;
        let uid = checks
            .run(move || peer_uid(socket.as_fd()))
            .await
            .map_err(|_| unverified())?
            .map_err(|_| unverified())?;
        // SAFETY: geteuid has no arguments and no side effects.
        verify_peer_uid(uid, unsafe { libc::geteuid() })
    }

    async fn probe_socket_live_async(path: PathBuf) -> bool {
        if Self::verify_socket_security_async(PeerChecks::shared(), path.clone())
            .await
            .is_err()
        {
            return false;
        }
        match tokio::time::timeout(SOCKET_PROBE_TIMEOUT, tokio::net::UnixStream::connect(&path))
            .await
        {
            Ok(Ok(_stream)) => true,
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::WouldBlock => true,
            Ok(Err(_)) | Err(_) => false,
        }
    }
}

#[cfg(unix)]
#[async_trait]
impl MacPasskeyBridge for UnixSocketMacPasskeyBridge {
    fn is_ready(&self) -> bool {
        self.socket_path
            .as_deref()
            .is_some_and(Self::probe_socket_live)
    }

    async fn is_ready_async(&self) -> bool {
        let Some(path) = self.socket_path.clone() else {
            return false;
        };
        Self::probe_socket_live_async(path).await
    }

    async fn invoke(
        &self,
        request: MacPasskeyBridgeRequest,
    ) -> Result<MacPasskeyBridgeResponse, PasskeyError> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixStream;

        let Some(path) = self.socket_path.as_deref() else {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket is not configured".to_owned(),
            });
        };
        Self::verify_socket_security_async(PeerChecks::shared(), path.to_path_buf()).await?;

        let (request_rp_id, request_origin) = match &request {
            MacPasskeyBridgeRequest::Assert { request, .. } => {
                (request.rp_id.clone(), request.origin.clone())
            }
            MacPasskeyBridgeRequest::Register { request, .. } => {
                (request.rp_id.clone(), request.origin.clone())
            }
        };

        let request_id = uuid::Uuid::new_v4().to_string();
        let envelope = MacPasskeyBridgeWireRequest {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request_id: request_id.clone(),
            auth_token: self.auth_token.clone(),
            payload: request,
        };
        let mut encoded = serde_json::to_vec(&envelope).map_err(|_| PasskeyError::Internal {
            code: "bridge_serialize_failed",
        })?;
        encoded.push(b'\n');

        let stream = UnixStream::connect(path)
            .await
            .map_err(|err| map_connect_io_error(&err))?;
        Self::verify_peer(PeerChecks::shared(), &stream).await?;
        let (reader_half, mut writer_half) = stream.into_split();

        writer_half
            .write_all(&encoded)
            .await
            .map_err(|err| map_transport_io_error(&err))?;
        writer_half
            .flush()
            .await
            .map_err(|err| map_transport_io_error(&err))?;

        let max_bytes = self.max_response_bytes;
        let mut bounded_reader = BufReader::new(reader_half.take((max_bytes + 1) as u64));
        let mut line_buf = Vec::new();
        let bytes_read = bounded_reader
            .read_until(b'\n', &mut line_buf)
            .await
            .map_err(|err| map_transport_io_error(&err))?;

        if bytes_read == 0 {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge closed the connection without a response".to_owned(),
            });
        }
        if line_buf.len() > max_bytes || !line_buf.ends_with(b"\n") {
            return Err(PasskeyError::Internal {
                code: "bridge_response_too_large",
            });
        }

        let wire_response: MacPasskeyBridgeWireResponse = serde_json::from_slice(&line_buf)
            .map_err(|_| PasskeyError::Internal {
                code: "bridge_invalid_response",
            })?;

        match wire_response {
            MacPasskeyBridgeWireResponse::Error {
                version,
                request_id: resp_id,
                error,
            } => {
                if version != MAC_PASSKEY_BRIDGE_VERSION {
                    return Err(PasskeyError::Internal {
                        code: "bridge_protocol_mismatch",
                    });
                }
                if let Some(id) = resp_id.as_deref()
                    && !id.is_empty()
                    && id != request_id
                {
                    return Err(PasskeyError::Internal {
                        code: "bridge_protocol_mismatch",
                    });
                }
                Err(map_bridge_wire_error(
                    &error,
                    &request_rp_id,
                    &request_origin,
                ))
            }
            MacPasskeyBridgeWireResponse::Ok {
                version,
                request_id: resp_id,
                payload,
            } => {
                if version != MAC_PASSKEY_BRIDGE_VERSION || resp_id != request_id {
                    return Err(PasskeyError::Internal {
                        code: "bridge_protocol_mismatch",
                    });
                }
                match &payload {
                    MacPasskeyBridgeResponse::Assertion { version, response } => {
                        if *version != MAC_PASSKEY_BRIDGE_VERSION {
                            return Err(PasskeyError::Internal {
                                code: "bridge_protocol_mismatch",
                            });
                        }
                        validate_assertion_response(response)?;
                    }
                    MacPasskeyBridgeResponse::Registration { version, response } => {
                        if *version != MAC_PASSKEY_BRIDGE_VERSION {
                            return Err(PasskeyError::Internal {
                                code: "bridge_protocol_mismatch",
                            });
                        }
                        validate_registration_response(response)?;
                    }
                }
                Ok(payload)
            }
        }
    }
}

#[cfg(unix)]
// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub(super) fn verify_peer_uid(peer_uid: u32, current_uid: u32) -> Result<(), PasskeyError> {
    if peer_uid != current_uid {
        return Err(PasskeyError::BridgeUnavailable {
            detail: "macOS passkey bridge peer is not owned by the current user".to_owned(),
        });
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn map_connect_io_error(err: &std::io::Error) -> PasskeyError {
    match err.kind() {
        std::io::ErrorKind::NotFound
        | std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::PermissionDenied => PasskeyError::BridgeUnavailable {
            detail: "could not connect to local macOS passkey bridge socket".to_owned(),
        },
        _ => PasskeyError::BridgeUnavailable {
            detail: "macOS passkey bridge socket connection failed".to_owned(),
        },
    }
}

#[cfg(unix)]
pub(super) fn map_transport_io_error(err: &std::io::Error) -> PasskeyError {
    match err.kind() {
        std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::UnexpectedEof => PasskeyError::BridgeUnavailable {
            detail: "macOS passkey bridge disconnected during ceremony".to_owned(),
        },
        std::io::ErrorKind::TimedOut => PasskeyError::TimedOut,
        _ => PasskeyError::Internal {
            code: "bridge_io_error",
        },
    }
}

#[cfg(unix)]
pub(super) fn strip_ansi_and_markup_once(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{07}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        // 8-bit C1 CSI sequence (U+009B ... [@-~]).
        if ch == '\u{9b}' {
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        // 8-bit C1 string sequences: DCS (0x90), SOS (0x98), OSC (0x9D), PM (0x9E), APC (0x9F).
        if matches!(ch, '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}') {
            while let Some(next) = chars.next() {
                if next == '\u{07}' || next == '\u{9c}' {
                    break;
                }
                if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
            continue;
        }
        if ch == '<' {
            let mut lookahead = chars.clone();
            let mut closed = false;
            for next in lookahead.by_ref() {
                if next == '<' {
                    break;
                }
                if next == '>' {
                    closed = true;
                    break;
                }
            }
            if closed {
                chars = lookahead;
                continue;
            }
        }
        out.push(ch);
    }
    out
}

#[cfg(unix)]
pub(super) fn strip_ansi_and_markup(input: &str) -> Option<String> {
    let mut current = strip_ansi_and_markup_once(input);
    let mut converged = false;
    for _ in 0..8 {
        let next = strip_ansi_and_markup_once(&current);
        if next == current {
            converged = true;
            break;
        }
        current = next;
    }
    // Fail closed when markup did not converge or left stray/unclosed angle brackets.
    if !converged || current.contains('<') || current.contains('>') {
        return None;
    }
    Some(current)
}

#[cfg(unix)]
pub(super) fn is_invisible_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{00ad}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

#[cfg(unix)]
pub(super) fn sanitize_bridge_detail(raw: Option<&str>, fallback: &str) -> String {
    let Some(detail) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback.to_owned();
    };
    let Some(stripped) = strip_ansi_and_markup(detail) else {
        return fallback.to_owned();
    };
    let without_controls: String = stripped
        .chars()
        .filter(|c| !c.is_control() && !is_invisible_format_char(*c))
        .collect();
    let redacted = redact::redact_diagnostic(&without_controls);
    let cleaned: String = redacted.chars().take(MAX_BRIDGE_DETAIL_CHARS).collect();
    if cleaned.trim().is_empty() {
        fallback.to_owned()
    } else {
        cleaned.trim().to_owned()
    }
}

#[cfg(unix)]
pub(super) fn map_bridge_wire_error(
    error: &MacPasskeyBridgeWireError,
    rp_id: &str,
    origin: &str,
) -> PasskeyError {
    match error.code.as_str() {
        "user_cancelled" => PasskeyError::UserCancelled,
        "timed_out" => PasskeyError::TimedOut,
        "human_presence_required" => PasskeyError::HumanPresenceRequired,
        "credential_not_found" => PasskeyError::CredentialNotFound,
        "origin_rp_id_mismatch" => PasskeyError::OriginRpIdMismatch,
        "invalid_request" => PasskeyError::InvalidRequest {
            reason: "passkey bridge rejected request as invalid",
        },
        "blocked_origin" | "blocked_host" => {
            if let HostAccessDecision::Blocked(signal) =
                evaluate_url(origin, BlockedActionKind::PasskeyAssertion)
            {
                return PasskeyError::BlockedOrigin { signal };
            }
            if let HostAccessDecision::Blocked(signal) = evaluate_passkey_rp_id(rp_id) {
                return PasskeyError::BlockedOrigin { signal };
            }
            PasskeyError::BlockedOrigin {
                signal: HumanHandoffSignal {
                    status: NEEDS_HUMAN_STATUS.to_owned(),
                    code: BLOCKED_HOST_CODE.to_owned(),
                    category: BlockedHostCategory::IdentityProvider,
                    action: BlockedActionKind::PasskeyAssertion,
                    matched_rule: rp_id.to_owned(),
                    origin: Some(origin.to_owned()),
                    reason:
                        "Passkey origin is blocked by the native bridge; human handoff is required."
                            .to_owned(),
                },
            }
        }
        "bridge_unavailable" => PasskeyError::BridgeUnavailable {
            detail: sanitize_bridge_detail(
                error.detail.as_deref(),
                "macOS AuthenticationServices bridge is unavailable",
            ),
        },
        "unauthorized" | "auth_failed" => PasskeyError::BridgeUnavailable {
            detail: "macOS passkey bridge authentication failed".to_owned(),
        },
        "unsupported_platform" => PasskeyError::UnsupportedPlatform {
            platform: PasskeyPlatform::current(),
            detail: sanitize_bridge_detail(
                error.detail.as_deref(),
                "native passkey bridge is unsupported on this platform",
            ),
        },
        "bridge_protocol_mismatch" | "protocol_mismatch" => PasskeyError::Internal {
            code: "bridge_protocol_mismatch",
        },
        _ => PasskeyError::Internal {
            code: "bridge_error",
        },
    }
}
