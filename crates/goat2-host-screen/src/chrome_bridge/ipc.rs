//! OS-hardened local IPC transport for the Chrome MV3 bridge (zero listening TCP ports).
//!
//! - macOS / Linux: POSIX Unix Domain Socket at `<data_dir>/run/chrome-bridge.sock` inside a
//!   non-symlink `0700` directory owned by `euid`, with a non-symlink `0600` socket verified via
//!   `lstat` (`S_IFSOCK`) and kernel `UnixStream::peer_cred()` UID matching on both sides.
//! - Windows: Named Pipe `\\.\pipe\goat2-chrome-bridge-<hash>` created with an explicit user-SID
//!   SDDL DACL (`D:(A;;GA;;;<USER_SID>)`), `PIPE_REJECT_REMOTE_CLIENTS`, and peer SID verification
//!   via `GetNamedPipeClientProcessId` + `OpenProcessToken` + `EqualSid`.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Socket filename inside `<data_dir>/run/` on Unix platforms.
pub const UNIX_SOCKET_FILENAME: &str = "chrome-bridge.sock";

/// Maximum `sockaddr_un.sun_path` length on macOS/BSD (including NUL terminator).
#[cfg(unix)]
const UNIX_SUN_PATH_LIMIT: usize = 104;

/// Errors returned while binding, validating, accepting, or connecting to local bridge IPC.
#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("IPC directory or socket failed security check: {0}")]
    InsecurePath(&'static str),
    #[error("IPC peer identity mismatch: {0}")]
    PeerMismatch(&'static str),
    #[error("Unix socket path exceeds platform sun_path limit")]
    SocketPathTooLong,
    #[error("bridge daemon is not listening at the local endpoint")]
    NotRunning,
    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Canonical Unix socket path for `data_dir` (`<data_dir>/run/chrome-bridge.sock`).
pub fn unix_socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join("run").join(UNIX_SOCKET_FILENAME)
}

/// Ensure `<dir>` exists as a private non-symlink directory (`0700`, owned by `euid` on Unix).
pub fn ensure_secure_run_dir(dir: &Path) -> Result<(), IpcError> {
    if let Some(parent) = dir.parent()
        && !parent.exists()
    {
        std::fs::create_dir_all(parent)?;
    }

    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(IpcError::InsecurePath(
                    "run directory must be a non-symlink directory",
                ));
            }
            verify_dir_security_meta(&meta)?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(IpcError::Io(e)),
            }
            let meta = std::fs::symlink_metadata(dir)?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(IpcError::InsecurePath(
                    "run directory must be a non-symlink directory",
                ));
            }
            verify_dir_security_meta(&meta)?;
        }
        Err(err) => return Err(IpcError::Io(err)),
    }
    Ok(())
}

/// Verify an existing directory is a non-symlink owned by `euid` with mode `0700` (Unix).
pub fn verify_secure_run_dir(dir: &Path) -> Result<(), IpcError> {
    let meta = std::fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(IpcError::InsecurePath(
            "run directory must be a non-symlink directory",
        ));
    }
    verify_dir_security_meta(&meta)
}

#[cfg(unix)]
fn verify_dir_security_meta(meta: &std::fs::Metadata) -> Result<(), IpcError> {
    use std::os::unix::fs::MetadataExt;
    let mode = meta.mode() & 0o777;
    if mode != 0o700 {
        return Err(IpcError::InsecurePath(
            "run directory permissions must be 0700",
        ));
    }
    // SAFETY: `geteuid` has no arguments or memory safety preconditions.
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid {
        return Err(IpcError::InsecurePath(
            "run directory owner must match effective UID",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn verify_dir_security_meta(_meta: &std::fs::Metadata) -> Result<(), IpcError> {
    Ok(())
}

/// Verify an existing Unix domain socket path: parent `0700` non-symlink + socket `0600` `S_IFSOCK`
/// non-symlink, both owned by `euid`.
#[cfg(unix)]
pub fn verify_unix_socket_security(sock_path: &Path) -> Result<(), IpcError> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    let parent = sock_path
        .parent()
        .ok_or(IpcError::InsecurePath("socket path has no parent"))?;
    verify_secure_run_dir(parent)?;

    let meta = std::fs::symlink_metadata(sock_path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IpcError::NotRunning
        } else {
            IpcError::Io(err)
        }
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_socket() {
        return Err(IpcError::InsecurePath(
            "socket path must be a non-symlink Unix domain socket",
        ));
    }
    let mode = meta.mode() & 0o777;
    if mode != 0o600 {
        return Err(IpcError::InsecurePath(
            "socket file permissions must be 0600",
        ));
    }
    // SAFETY: `geteuid` has no arguments or memory safety preconditions.
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid {
        return Err(IpcError::InsecurePath(
            "socket owner must match effective UID",
        ));
    }
    Ok(())
}

/// Cross-platform async bidirectional local IPC stream.
pub struct IpcStream {
    #[cfg(unix)]
    inner: tokio::net::UnixStream,
    #[cfg(windows)]
    inner: windows_ipc::WindowsPipeStream,
}

impl AsyncRead for IpcStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for IpcStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Cross-platform hardened local IPC listener.
pub struct IpcListener {
    #[cfg(unix)]
    listener: tokio::net::UnixListener,
    #[cfg(unix)]
    socket_path: PathBuf,
    #[cfg(windows)]
    server: windows_ipc::WindowsPipeListener,
}

impl IpcListener {
    /// Bind the local Chrome bridge IPC endpoint under `data_dir`.
    pub fn bind(data_dir: &Path) -> Result<Self, IpcError> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::PermissionsExt;

            let run_dir = data_dir.join("run");
            ensure_secure_run_dir(&run_dir)?;
            let sock_path = unix_socket_path(data_dir);
            if sock_path.as_os_str().as_bytes().len() >= UNIX_SUN_PATH_LIMIT {
                return Err(IpcError::SocketPathTooLong);
            }
            if let Ok(meta) = std::fs::symlink_metadata(&sock_path) {
                if meta.file_type().is_symlink() {
                    return Err(IpcError::InsecurePath(
                        "refusing to unlink symlink at socket path",
                    ));
                }
                let _ = std::fs::remove_file(&sock_path);
            }
            let listener = tokio::net::UnixListener::bind(&sock_path)?;
            // Parent `run/` is already mode 0700 owned by euid; immediately lock socket to 0600.
            std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))?;
            verify_unix_socket_security(&sock_path)?;
            Ok(Self {
                listener,
                socket_path: sock_path,
            })
        }
        #[cfg(windows)]
        {
            let server = windows_ipc::WindowsPipeListener::bind(data_dir)?;
            Ok(Self { server })
        }
    }

    /// Accept the next peer connection after verifying peer UID / SID identity.
    pub async fn accept(&mut self) -> Result<IpcStream, IpcError> {
        #[cfg(unix)]
        {
            let (stream, _addr) = self.listener.accept().await?;
            let cred = stream
                .peer_cred()
                .map_err(|_| IpcError::PeerMismatch("could not query Unix peer_cred"))?;
            // SAFETY: `geteuid` has no arguments or memory safety preconditions.
            let expected_uid = unsafe { libc::geteuid() };
            if cred.uid() != expected_uid {
                return Err(IpcError::PeerMismatch(
                    "Unix peer UID does not match host effective UID",
                ));
            }
            Ok(IpcStream { inner: stream })
        }
        #[cfg(windows)]
        {
            let stream = self.server.accept().await?;
            Ok(IpcStream { inner: stream })
        }
    }

    /// Human-readable diagnostic endpoint string (contains no secrets).
    pub fn endpoint_display(&self) -> String {
        #[cfg(unix)]
        {
            self.socket_path.display().to_string()
        }
        #[cfg(windows)]
        {
            self.server.pipe_name().to_owned()
        }
    }
}

#[cfg(unix)]
impl Drop for IpcListener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

/// Connect from the Native Messaging shim to the running local `goat2-host` IPC endpoint,
/// verifying directory/socket security and peer UID/SID before returning the stream.
pub async fn connect_ipc(data_dir: &Path) -> Result<IpcStream, IpcError> {
    #[cfg(unix)]
    {
        let sock_path = unix_socket_path(data_dir);
        verify_unix_socket_security(&sock_path)?;
        let stream = tokio::net::UnixStream::connect(&sock_path)
            .await
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                    IpcError::NotRunning
                }
                _ => IpcError::Io(err),
            })?;
        let cred = stream
            .peer_cred()
            .map_err(|_| IpcError::PeerMismatch("could not query server peer_cred"))?;
        // SAFETY: `geteuid` has no arguments or memory safety preconditions.
        let expected_uid = unsafe { libc::geteuid() };
        if cred.uid() != expected_uid {
            return Err(IpcError::PeerMismatch(
                "host socket peer UID does not match shim effective UID",
            ));
        }
        Ok(IpcStream { inner: stream })
    }
    #[cfg(windows)]
    {
        let stream = windows_ipc::connect(data_dir).await?;
        Ok(IpcStream { inner: stream })
    }
}

/// Build the Windows Named Pipe SDDL string granting access strictly to `user_sid`.
pub fn build_windows_pipe_sddl(user_sid: &str) -> String {
    format!("D:(A;;GA;;;{user_sid})")
}

/// Compute the deterministic Windows Named Pipe path for `user_sid` and `data_dir`.
pub fn compute_windows_pipe_name(user_sid: &str, data_dir: Option<&Path>) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(user_sid.as_bytes());
    if let Some(dir) = data_dir {
        hasher.update(b"|");
        hasher.update(dir.to_string_lossy().as_bytes());
    }
    let digest = hasher.finalize();
    let short_hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!(r"\\.\pipe\goat2-chrome-bridge-{short_hex}")
}

#[cfg(windows)]
mod windows_ipc {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::pin::Pin;
    use std::ptr;
    use std::task::{Context, Poll};

    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
    use tokio::net::windows::named_pipe::{
        ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Pipes::{
        GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    use super::{IpcError, build_windows_pipe_sddl, compute_windows_pipe_name};

    pub enum WindowsPipeStream {
        Server(NamedPipeServer),
        Client(NamedPipeClient),
    }

    impl AsyncRead for WindowsPipeStream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            match &mut *self {
                Self::Server(s) => Pin::new(s).poll_read(cx, buf),
                Self::Client(c) => Pin::new(c).poll_read(cx, buf),
            }
        }
    }

    impl AsyncWrite for WindowsPipeStream {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            match &mut *self {
                Self::Server(s) => Pin::new(s).poll_write(cx, buf),
                Self::Client(c) => Pin::new(c).poll_write(cx, buf),
            }
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            match &mut *self {
                Self::Server(s) => Pin::new(s).poll_flush(cx),
                Self::Client(c) => Pin::new(c).poll_flush(cx),
            }
        }

        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            match &mut *self {
                Self::Server(s) => Pin::new(s).poll_shutdown(cx),
                Self::Client(c) => Pin::new(c).poll_shutdown(cx),
            }
        }
    }

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an owned Win32 kernel handle.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct LocalMem(*mut c_void);
    impl Drop for LocalMem {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by LocalAlloc via Advapi32 helpers.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    fn process_user_sid_words(process: HANDLE) -> Result<(Vec<usize>, String), IpcError> {
        let mut raw_token: HANDLE = ptr::null_mut();
        // SAFETY: `process` is a valid process handle and `raw_token` receives a real handle.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw_token) } == 0
            || raw_token.is_null()
        {
            return Err(IpcError::Io(io::Error::last_os_error()));
        }
        let token = OwnedHandle(raw_token);
        let mut needed: u32 = 0;
        // SAFETY: size-only query with null buffer returns required byte count.
        unsafe {
            GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &mut needed);
        }
        let min_len = std::mem::size_of::<TOKEN_USER>();
        if (needed as usize) < min_len {
            return Err(IpcError::Io(io::Error::last_os_error()));
        }
        let word_count = (needed as usize).div_ceil(std::mem::size_of::<usize>());
        let mut buf = vec![0usize; word_count];
        let byte_cap = (word_count * std::mem::size_of::<usize>()) as u32;
        // SAFETY: `buf` is pointer-aligned (`usize`) and holds at least `needed >= size_of::<TOKEN_USER>()` bytes.
        if unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buf.as_mut_ptr().cast::<c_void>(),
                byte_cap,
                &mut needed,
            )
        } == 0
            || (needed as usize) < min_len
        {
            return Err(IpcError::Io(io::Error::last_os_error()));
        }
        // SAFETY: `buf` is `usize`-aligned and begins with `TOKEN_USER` whose `User.Sid` points into `buf`.
        let user_sid = unsafe { (*(buf.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        let mut wide_ptr: *mut u16 = ptr::null_mut();
        // SAFETY: `user_sid` is valid for the lifetime of `buf`.
        if unsafe { ConvertSidToStringSidW(user_sid, &mut wide_ptr) } == 0 || wide_ptr.is_null() {
            return Err(IpcError::Io(io::Error::last_os_error()));
        }
        let _wide_guard = LocalMem(wide_ptr.cast::<c_void>());
        let mut len = 0usize;
        // SAFETY: `ConvertSidToStringSidW` returns a NUL-terminated UTF-16 string.
        while unsafe { *wide_ptr.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: slice covers the NUL-terminated wide string length computed above.
        let sid_string =
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(wide_ptr, len) });
        Ok((buf, sid_string))
    }

    fn verify_process_sid_equals(pid: u32, expected_token_words: &[usize]) -> Result<(), IpcError> {
        // SAFETY: opening the peer process with limited query rights only.
        let proc_raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if proc_raw.is_null() {
            return Err(IpcError::PeerMismatch("OpenProcess failed for pipe peer"));
        }
        let proc_handle = OwnedHandle(proc_raw);
        let (peer_words, _) = process_user_sid_words(proc_handle.0)?;
        // SAFETY: both buffers are `usize`-aligned and contain valid `TOKEN_USER` structs.
        let expected_sid = unsafe {
            (*(expected_token_words.as_ptr().cast::<TOKEN_USER>()))
                .User
                .Sid
        };
        // SAFETY: same as above.
        let peer_sid = unsafe { (*(peer_words.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        // SAFETY: both SID pointers are valid.
        if unsafe { EqualSid(expected_sid, peer_sid) } == 0 {
            return Err(IpcError::PeerMismatch(
                "Windows Named Pipe peer SID does not match current user SID",
            ));
        }
        Ok(())
    }

    fn verify_client_sid(
        server: &NamedPipeServer,
        expected_token_words: &[usize],
    ) -> Result<(), IpcError> {
        let mut client_pid: u32 = 0;
        let handle = server.as_raw_handle() as HANDLE;
        // SAFETY: `handle` is an active NamedPipeServer handle.
        if unsafe { GetNamedPipeClientProcessId(handle, &mut client_pid) } == 0 {
            return Err(IpcError::PeerMismatch("GetNamedPipeClientProcessId failed"));
        }
        verify_process_sid_equals(client_pid, expected_token_words)
    }

    fn verify_server_sid(
        client: &NamedPipeClient,
        expected_token_words: &[usize],
    ) -> Result<(), IpcError> {
        let mut server_pid: u32 = 0;
        let handle = client.as_raw_handle() as HANDLE;
        // SAFETY: `handle` is an active NamedPipeClient handle.
        if unsafe { GetNamedPipeServerProcessId(handle, &mut server_pid) } == 0 {
            return Err(IpcError::PeerMismatch("GetNamedPipeServerProcessId failed"));
        }
        verify_process_sid_equals(server_pid, expected_token_words)
    }

    fn create_pipe_instance(
        pipe_name: &str,
        sddl: &str,
        first: bool,
    ) -> Result<NamedPipeServer, IpcError> {
        let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd: *mut c_void = ptr::null_mut();
        // SAFETY: `wide_sddl` is NUL-terminated UTF-16; `sd` receives a LocalAlloc descriptor.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        } == 0
            || sd.is_null()
        {
            return Err(IpcError::Io(io::Error::last_os_error()));
        }
        let _sd_guard = LocalMem(sd);
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let mut opts = ServerOptions::new();
        opts.first_pipe_instance(first).reject_remote_clients(true);
        // SAFETY: `sa` points to a valid `SECURITY_ATTRIBUTES` struct for the duration of creation.
        let server = unsafe {
            opts.create_with_security_attributes_raw(
                pipe_name,
                (&mut sa as *mut SECURITY_ATTRIBUTES).cast::<c_void>(),
            )
        }?;
        Ok(server)
    }

    pub struct WindowsPipeListener {
        pipe_name: String,
        sddl: String,
        owner_token_words: Vec<usize>,
        current: Option<NamedPipeServer>,
    }

    impl WindowsPipeListener {
        pub fn bind(data_dir: &Path) -> Result<Self, IpcError> {
            // SAFETY: `GetCurrentProcess` returns a pseudo-handle requiring no close.
            let (owner_token_words, sid_string) =
                process_user_sid_words(unsafe { GetCurrentProcess() })?;
            let pipe_name = compute_windows_pipe_name(&sid_string, Some(data_dir));
            let sddl = build_windows_pipe_sddl(&sid_string);
            let server = create_pipe_instance(&pipe_name, &sddl, true)?;
            Ok(Self {
                pipe_name,
                sddl,
                owner_token_words,
                current: Some(server),
            })
        }

        pub fn pipe_name(&self) -> &str {
            &self.pipe_name
        }

        pub async fn accept(&mut self) -> Result<WindowsPipeStream, IpcError> {
            let server = match self.current.take() {
                Some(s) => s,
                None => create_pipe_instance(&self.pipe_name, &self.sddl, false)?,
            };
            server.connect().await?;
            // Immediately prepare the next pipe instance before returning this connected client.
            self.current = Some(create_pipe_instance(&self.pipe_name, &self.sddl, false)?);
            verify_client_sid(&server, &self.owner_token_words)?;
            Ok(WindowsPipeStream::Server(server))
        }
    }

    pub async fn connect(data_dir: &Path) -> Result<WindowsPipeStream, IpcError> {
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle requiring no close.
        let (own_token_words, sid_string) = process_user_sid_words(unsafe { GetCurrentProcess() })?;
        let pipe_name = compute_windows_pipe_name(&sid_string, Some(data_dir));
        let mut attempts = 0u8;
        let client = loop {
            match ClientOptions::new().open(&pipe_name) {
                Ok(c) => break c,
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && attempts < 4 => {
                    attempts += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
                Err(err) if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {
                    return Err(IpcError::NotRunning);
                }
                Err(err) => return Err(IpcError::Io(err)),
            }
        };
        verify_server_sid(&client, &own_token_words)?;
        Ok(WindowsPipeStream::Client(client))
    }
}
