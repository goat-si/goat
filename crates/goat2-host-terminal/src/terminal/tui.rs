//! Local relay for a TUI's arguments and environment. hc 0.1.22 persists `terminal.run`'s argv
//! and env in its registry, even for a terminal with `keep=false`, and lists the argv to every
//! client. A CLI argument can hold a credential (Claude's merged `--settings` JSON, a Codex `-c`
//! override), so hc gets only `goat2-host --terminal-tui <program>` and, in its environment, the
//! one-use socket/pipe path; the arguments and environment come through the relay.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const LAUNCH_FLAG: &str = "--terminal-tui";
pub const LAUNCH_SOCKET: &str = "GOAT2_TERMINAL_LAUNCH_SOCKET";

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const RELAY_PREFIX: &str = "g2-tui-";
/// Maximum relay payload size accepted by `tui::exec` on both Unix and Windows.
const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

type Environment = BTreeMap<OsString, OsString>;

mod shared {
    use super::*;

    /// What the relay carries: the CLI's arguments after its program, its environment, and the
    /// host's own inspector decision. The launcher runs under whichever hc started it, so it never
    /// reads that decision from its own environment; a payload without it (an older host) means no
    /// inspector.
    #[derive(serde::Serialize, serde::Deserialize)]
    pub struct Payload {
        pub args: Vec<OsString>,
        pub env: Vec<(OsString, OsString)>,
        #[serde(default)]
        pub keep_inspector: bool,
    }
}

#[cfg(not(any(test, feature = "test-support")))]
use shared::Payload;
#[cfg(any(test, feature = "test-support"))]
pub use shared::Payload;

fn read_payload<R: Read>(reader: R) -> io::Result<Payload> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_PAYLOAD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("relay payload exceeded {MAX_PAYLOAD_BYTES} byte limit"),
        ));
    }
    serde_json::from_slice(&bytes).map_err(Into::into)
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
struct CancelableRead<R> {
    inner: R,
    cancelled: Arc<AtomicBool>,
}

impl<R: Read> Read for CancelableRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "relay read cancelled after timeout",
            ));
        }
        self.inner.read(buf)
    }
}

/// Reads a relay payload on a helper thread bounded by `timeout`.
///
/// Returns `TimedOut` immediately without spawning when `timeout.is_zero()`. On timeout, sets
/// `cancelled` (blocking new or inter-chunk reads) and polls for worker exit while repeatedly
/// invoking `cancel_io` up to a short outer cap (`1s`), closing the thread-startup and
/// inter-chunk `CancelIoEx` TOCTOU windows so `tui::exec` never deadlocks on `join()`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn read_payload_bounded<R, C>(reader: R, timeout: Duration, mut cancel_io: C) -> io::Result<Payload>
where
    R: Read + Send + 'static,
    C: FnMut(),
{
    const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(10);
    const CANCEL_JOIN_CAP: Duration = Duration::from_secs(1);

    if timeout.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "timed out waiting for relay payload",
        ));
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let handle = std::thread::spawn(move || {
        let cancelable = CancelableRead {
            inner: reader,
            cancelled: worker_cancelled,
        };
        let _ = tx.send(read_payload(cancelable));
    });
    match rx.recv_timeout(timeout) {
        Ok(result) => {
            let _ = handle.join();
            result
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            cancelled.store(true, Ordering::Release);
            let cancel_deadline = Instant::now() + CANCEL_JOIN_CAP;
            loop {
                cancel_io();
                let now = Instant::now();
                if now >= cancel_deadline {
                    break;
                }
                match rx.recv_timeout(CANCEL_POLL_INTERVAL.min(cancel_deadline - now)) {
                    Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        let _ = handle.join();
                        break;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                }
            }
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "timed out after {}ms waiting for relay payload",
                    timeout.as_millis()
                ),
            ))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            let _ = handle.join();
            Err(io::Error::other("relay reader thread exited unexpectedly"))
        }
    }
}

const DEFAULT_COLORTERM: &str = "truecolor";
pub(crate) const STRIPPED_TERMINAL_ENV_KEYS: [&str; 4] = [
    "NO_COLOR",
    "COLORFGBG",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
];

fn is_env_key(name: &OsStr, expected: &str) -> bool {
    if cfg!(windows) {
        name.to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(expected))
    } else {
        name == expected
    }
}

pub(crate) fn is_stripped_terminal_env(name: &OsStr) -> bool {
    STRIPPED_TERMINAL_ENV_KEYS
        .into_iter()
        .any(|key| is_env_key(name, key))
}

pub(crate) fn is_colorterm_key(name: &OsStr) -> bool {
    is_env_key(name, "COLORTERM")
}

fn is_launch_socket_var(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(LAUNCH_SOCKET))
}

fn terminal_variable(name: &OsStr) -> bool {
    if cfg!(windows) {
        name.to_str().is_some_and(|s| {
            s.len() >= 3 && s[..3].eq_ignore_ascii_case("HC_")
                || s.eq_ignore_ascii_case("TERM")
                || s.eq_ignore_ascii_case("COLORTERM")
                || s.eq_ignore_ascii_case("PWD")
        })
    } else {
        name.as_encoded_bytes().starts_with(b"HC_")
            || matches!(name.to_str(), Some("TERM" | "COLORTERM" | "PWD"))
    }
}

/// The CLI's command from the relay payload and the terminal's own variables. No Node inspector
/// in its argv or environment unless the host that sent the payload allowed one
/// (`goat2_engine_api::node_inspector`); nothing here reads this process's environment.
fn cli_command(
    program: &OsStr,
    payload: Payload,
    terminal: impl Iterator<Item = (OsString, OsString)>,
) -> std::process::Command {
    use goat2_engine_api::node_inspector as inspector;
    let Payload {
        args,
        env,
        keep_inspector,
    } = payload;
    let env: Vec<(OsString, OsString)> = env
        .into_iter()
        .filter(|(name, value)| {
            !(is_launch_socket_var(name)
                || is_stripped_terminal_env(name)
                || (is_colorterm_key(name) && value.is_empty()))
        })
        .collect();
    let payload_has_colorterm = env
        .iter()
        .any(|(name, value)| is_colorterm_key(name) && !value.is_empty());
    let terminal: Vec<(OsString, OsString)> = terminal
        .filter(|(name, value)| {
            !(is_launch_socket_var(name)
                || is_stripped_terminal_env(name)
                || (is_colorterm_key(name) && (value.is_empty() || payload_has_colorterm)))
        })
        .collect();
    let has_colorterm = payload_has_colorterm
        || terminal
            .iter()
            .any(|(name, value)| is_colorterm_key(name) && !value.is_empty());
    let (args, _) =
        inspector::strip_inspector_args_decided(program, &args, &env, false, None, keep_inspector);
    let mut command = std::process::Command::new(program);
    command.args(args).env_clear().envs(env).envs(terminal);
    if !has_colorterm {
        command.env("COLORTERM", DEFAULT_COLORTERM);
    }
    inspector::remove_inspector_node_options_decided(&mut command, false, keep_inspector);
    command
}

/// Security Descriptor Definition Language (SDDL) string for the Windows single-use relay pipe:
/// protected DACL allowing only SYSTEM and the current user SID, plus mandatory integrity label
/// matching the host's token elevation (`HI` when elevated, `ME` otherwise).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn pipe_sddl(sid: &str, elevated: bool) -> String {
    let integrity = if elevated { "HI" } else { "ME" };
    format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})S:(ML;;NRNW;;;{integrity})")
}

#[cfg(unix)]
mod unix {
    use std::ffi::OsString;
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use goat2_engine_api::vault_fence::HostFolder;
    use tokio::io::AsyncWriteExt;

    use super::{
        Environment, HANDSHAKE_TIMEOUT, LAUNCH_SOCKET, Payload, RELAY_PREFIX, cli_command,
        read_payload, terminal_variable,
    };

    /// A relay directory lives at most one handshake; older ones were left by a host that died
    /// mid hand-off.
    const STALE_AFTER: Duration = Duration::from_secs(60);

    pub struct Relay {
        _folder: HostFolder,
        pub socket: PathBuf,
        listener: tokio::net::UnixListener,
    }

    impl Relay {
        pub fn bind() -> io::Result<Self> {
            // Unix sockets have short path limits. A private directory protects the socket even
            // on a shared /tmp and a new random path is used for every launch.
            let folder = HostFolder::new_in(Path::new("/tmp"), RELAY_PREFIX)?;
            let socket = folder.path().join("s");
            let listener = tokio::net::UnixListener::bind(&socket)?;
            Ok(Self {
                _folder: folder,
                socket,
                listener,
            })
        }

        pub async fn send(&self, args: Vec<OsString>, env: Environment) -> io::Result<()> {
            let payload = Payload {
                args,
                env: env.into_iter().collect(),
                keep_inspector: goat2_engine_api::node_inspector::inspector_allowed(),
            };
            tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
                let (mut stream, _) = self.listener.accept().await?;
                // Unlink before sending so a second process cannot connect or read the data.
                std::fs::remove_file(&self.socket)?;
                stream.write_all(&serde_json::to_vec(&payload)?).await?;
                stream.shutdown().await
            })
            .await?
        }
    }

    /// Remove this user's relay directories that outlived any hand-off (the host died in one).
    pub fn sweep_stale_relays() {
        sweep_relays_in(Path::new("/tmp"), STALE_AFTER);
    }

    pub fn sweep_relays_in(root: &Path, older_than: Duration) {
        use std::os::unix::fs::MetadataExt;
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        // SAFETY: getuid has no preconditions and touches no memory.
        let uid = unsafe { libc::getuid() };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_prefix(RELAY_PREFIX)) else {
                continue;
            };
            // Older versions gave them a longer name.
            let is_tag = id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
            if !is_tag && uuid::Uuid::try_parse(id).is_err() {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let stale = meta
                .modified()
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|age| age >= older_than);
            if meta.is_dir() && meta.uid() == uid && stale {
                let _ = std::fs::remove_file(path.join("s"));
                let _ = std::fs::remove_dir(&path);
            }
        }
    }

    pub fn exec(mut argv: impl Iterator<Item = OsString>) -> io::Error {
        let result = (|| -> io::Result<io::Error> {
            let program = argv.next().ok_or(io::Error::other("missing CLI"))?;
            if argv.next().is_some() {
                return Err(io::Error::other(
                    "CLI arguments come only through the relay",
                ));
            }
            let path =
                std::env::var_os(LAUNCH_SOCKET).ok_or(io::Error::other("missing launch socket"))?;
            let stream = std::os::unix::net::UnixStream::connect(path)?;
            // macOS answers EINVAL to SO_RCVTIMEO once the relay has already written and closed;
            // the read below then returns at once, so the timeout is not needed in that case.
            if let Err(err) = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))
                && err.kind() != io::ErrorKind::InvalidInput
            {
                return Err(err);
            }
            let payload = read_payload(stream)?;
            let terminal = std::env::vars_os().filter(|(name, _)| terminal_variable(name));
            Ok(cli_command(&program, payload, terminal).exec())
        })();
        match result {
            Ok(err) | Err(err) => err,
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::{OsStr, OsString, c_void};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::PathBuf;
    use std::ptr;
    use std::time::{Duration, Instant};

    use tokio::io::AsyncWriteExt;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    use super::{
        Environment, HANDSHAKE_TIMEOUT, LAUNCH_SOCKET, Payload, RELAY_PREFIX, cli_command,
        pipe_sddl, read_payload_bounded, terminal_variable,
    };

    type Handle = *mut c_void;
    type Bool = i32;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_CLASS: i32 = 1;
    const TOKEN_ELEVATION_CLASS: i32 = 20;
    const SDDL_REVISION_1: u32 = 1;
    const ERROR_PIPE_BUSY: i32 = 231;
    // SECURITY_IDENTIFICATION (0x0001_0000); Rust's OpenOptionsExt::security_qos_flags ORs
    // SECURITY_SQOS_PRESENT (0x0010_0000) so the pipe server cannot impersonate the launcher.
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;

    #[repr(C)]
    struct SecurityAttributes {
        n_length: u32,
        lp_security_descriptor: *mut c_void,
        b_inherit_handle: Bool,
    }

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }

    #[repr(C)]
    struct TokenUser {
        user: SidAndAttributes,
    }

    #[repr(C)]
    struct TokenElevation {
        token_is_elevated: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(h_object: Handle) -> Bool;
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        fn CancelIoEx(h_file: Handle, lp_overlapped: *const c_void) -> Bool;
        fn SetConsoleCtrlHandler(
            handler_routine: Option<unsafe extern "system" fn(u32) -> Bool>,
            add: Bool,
        ) -> Bool;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: u32,
            token_handle: *mut Handle,
        ) -> Bool;
        fn GetTokenInformation(
            token_handle: Handle,
            token_information_class: i32,
            token_information: *mut c_void,
            token_information_length: u32,
            return_length: *mut u32,
        ) -> Bool;
        fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> Bool;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> Bool;
    }

    struct OwnedHandle(Handle);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an owned Win32 kernel handle opened by `OpenProcessToken`.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct LocalMemGuard(*mut c_void);

    impl Drop for LocalMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `ConvertSidToStringSidW` or
                // `ConvertStringSecurityDescriptorToSecurityDescriptorW` via LocalAlloc and is
                // freed exactly once here.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    /// Queries the current process token for its user SID string and elevation state, then
    /// compiles a fail-closed Windows security descriptor for the single-use relay pipe.
    fn current_user_pipe_sd() -> io::Result<LocalMemGuard> {
        let mut raw_token: Handle = ptr::null_mut();
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle requiring no close; `raw_token`
        // receives a real handle wrapped immediately in `OwnedHandle`.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) } == 0
            || raw_token.is_null()
        {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle(raw_token);

        let min_user_len = std::mem::size_of::<TokenUser>();
        let mut len: u32 = 0;
        // SAFETY: size-only query with null buffer returns required byte count in `len`.
        unsafe {
            GetTokenInformation(token.0, TOKEN_USER_CLASS, ptr::null_mut(), 0, &mut len);
        }
        if (len as usize) < min_user_len {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: `buf` is 8-byte aligned and holds at least `len` bytes.
        if unsafe {
            GetTokenInformation(
                token.0,
                TOKEN_USER_CLASS,
                buf.as_mut_ptr().cast(),
                len,
                &mut len,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if (len as usize) < min_user_len || (len as usize) > buf.len() * std::mem::size_of::<u64>()
        {
            return Err(io::Error::other(
                "GetTokenInformation(TokenUser) returned truncated buffer",
            ));
        }
        // SAFETY: `GetTokenInformation(TokenUser)` succeeded and wrote at least
        // `size_of::<TokenUser>()` bytes into 8-byte aligned `buf`.
        let sid = unsafe { (*buf.as_ptr().cast::<TokenUser>()).user.sid };
        if sid.is_null() {
            return Err(io::Error::other("current process token had null user SID"));
        }

        let mut sid_wide: *mut u16 = ptr::null_mut();
        // SAFETY: `sid` points into `buf` (live here); `sid_wide` is freed by `LocalMemGuard`.
        if unsafe { ConvertSidToStringSidW(sid, &mut sid_wide) } == 0 || sid_wide.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _sid_guard = LocalMemGuard(sid_wide.cast());
        // SAFETY: `ConvertSidToStringSidW` returns a NUL-terminated UTF-16 string.
        let sid_string = unsafe {
            let mut chars = 0usize;
            while *sid_wide.add(chars) != 0 {
                chars += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(sid_wide, chars))
        };
        if sid_string.is_empty() {
            return Err(io::Error::other(
                "current process user SID string was empty",
            ));
        }

        let mut elevation = TokenElevation {
            token_is_elevated: 0,
        };
        let mut elev_len: u32 = 0;
        // SAFETY: `elevation` has exact `TOKEN_ELEVATION` layout and size.
        if unsafe {
            GetTokenInformation(
                token.0,
                TOKEN_ELEVATION_CLASS,
                (&mut elevation as *mut TokenElevation).cast(),
                std::mem::size_of::<TokenElevation>() as u32,
                &mut elev_len,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if (elev_len as usize) < std::mem::size_of::<TokenElevation>() {
            return Err(io::Error::other(
                "GetTokenInformation(TokenElevation) returned truncated buffer",
            ));
        }

        let sddl = pipe_sddl(&sid_string, elevation.token_is_elevated != 0);
        let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut sd: *mut c_void = ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated UTF-16; `sd` is allocated with LocalAlloc and owned by
        // the returned `LocalMemGuard`.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        } == 0
            || sd.is_null()
        {
            return Err(io::Error::last_os_error());
        }
        Ok(LocalMemGuard(sd))
    }

    pub struct Relay {
        pub socket: PathBuf,
        server: tokio::sync::Mutex<Option<NamedPipeServer>>,
    }

    impl Relay {
        pub fn bind() -> io::Result<Self> {
            // Fail closed: never create a relay pipe with the default permissive DACL.
            let sd = current_user_pipe_sd()?;
            let mut sa = SecurityAttributes {
                n_length: std::mem::size_of::<SecurityAttributes>() as u32,
                lp_security_descriptor: sd.0,
                b_inherit_handle: 0,
            };
            let pipe_name = format!(
                r"\\.\pipe\{RELAY_PREFIX}{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4().simple()
            );
            let mut opts = ServerOptions::new();
            opts.first_pipe_instance(true)
                .max_instances(1)
                .reject_remote_clients(true);
            // SAFETY: `sa` is valid and `sd` remains live until after
            // `create_with_security_attributes_raw` returns.
            let server = unsafe {
                opts.create_with_security_attributes_raw(
                    &pipe_name,
                    (&mut sa as *mut SecurityAttributes).cast(),
                )
            }?;
            drop(sd);
            Ok(Self {
                socket: PathBuf::from(pipe_name),
                server: tokio::sync::Mutex::new(Some(server)),
            })
        }

        pub async fn send(&self, args: Vec<OsString>, env: Environment) -> io::Result<()> {
            let mut server = self
                .server
                .lock()
                .await
                .take()
                .ok_or_else(|| io::Error::other("relay already used"))?;
            let payload = Payload {
                args,
                env: env.into_iter().collect(),
                keep_inspector: goat2_engine_api::node_inspector::inspector_allowed(),
            };
            let encoded = serde_json::to_vec(&payload)?;
            let send_fut = async {
                server.connect().await?;
                server.write_all(&encoded).await?;
                server.flush().await
            };
            let result = tokio::time::timeout(HANDSHAKE_TIMEOUT, send_fut).await;
            drop(server);
            result?
        }
    }

    /// Windows named pipes live only in kernel memory and vanish automatically when closed.
    pub fn sweep_stale_relays() {}

    unsafe extern "system" fn ignore_ctrl_c_for_child(ctrl_type: u32) -> Bool {
        if ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT {
            1
        } else {
            0
        }
    }

    fn open_relay_pipe(path: &OsStr, deadline: Instant) -> io::Result<std::fs::File> {
        const RETRY_DELAY: Duration = Duration::from_millis(20);
        loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(path)
            {
                Ok(file) => return Ok(file),
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            format!("relay pipe stayed busy: {err}"),
                        ));
                    }
                    std::thread::sleep(RETRY_DELAY.min(deadline - now));
                }
                Err(err) => return Err(err),
            }
        }
    }

    struct SharedFile(std::sync::Arc<std::fs::File>);

    impl io::Read for SharedFile {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            (&*self.0).read(buf)
        }
    }

    /// Reads the relay payload within `timeout`, cancelling a stalled synchronous `ReadFile` via
    /// `CancelIoEx` (retried across startup/inter-chunk windows) if the host stops responding.
    fn read_payload_with_timeout(pipe: std::fs::File, timeout: Duration) -> io::Result<Payload> {
        use std::os::windows::io::AsRawHandle;
        use std::sync::Arc;

        let pipe = Arc::new(pipe);
        let raw_pipe = Arc::clone(&pipe);
        read_payload_bounded(SharedFile(pipe), timeout, move || {
            // SAFETY: `raw_pipe` stays alive in this `Arc` across `CancelIoEx`, so its raw handle
            // is valid; a null overlapped pointer cancels all pending I/O on this handle.
            unsafe {
                CancelIoEx(raw_pipe.as_raw_handle().cast(), ptr::null());
            }
        })
    }

    /// Starts the interactive TUI child suspended (keeping the inherited ConPTY console), assigns
    /// it to a kill-on-close Job Object, then resumes it so terminating this relay wrapper never
    /// leaves an orphaned CLI process tree on Windows.
    pub(super) fn spawn_cli_in_job(
        command: &mut std::process::Command,
    ) -> io::Result<(std::process::Child, std::os::windows::io::OwnedHandle)> {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(goat2_engine_api::spawn_guard::CREATE_SUSPENDED);
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())?;
        match goat2_engine_api::windows_job::own_std_before_resume(&child) {
            Ok(job) => Ok((child, job)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    pub fn exec(mut argv: impl Iterator<Item = OsString>) -> io::Error {
        let result = (|| -> io::Result<i32> {
            let program = argv.next().ok_or_else(|| io::Error::other("missing CLI"))?;
            if argv.next().is_some() {
                return Err(io::Error::other(
                    "CLI arguments come only through the relay",
                ));
            }
            let path = std::env::var_os(LAUNCH_SOCKET)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| io::Error::other("missing launch socket"))?;
            let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
            let pipe = open_relay_pipe(&path, deadline)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            let payload = read_payload_with_timeout(pipe, remaining)?;
            let terminal = std::env::vars_os().filter(|(name, _)| terminal_variable(name));
            // Register before spawning so a Ctrl+C / Ctrl+Break arriving right as the child starts
            // reaches the child TUI without terminating this wrapper before it forwards the exit
            // code.
            // SAFETY: `ignore_ctrl_c_for_child` is a valid console control handler function.
            unsafe {
                SetConsoleCtrlHandler(Some(ignore_ctrl_c_for_child), 1);
            }
            let mut cmd = cli_command(&program, payload, terminal);
            let (mut child, _job) = spawn_cli_in_job(&mut cmd)?;
            let status = child.wait()?;
            Ok(status.code().unwrap_or(1))
        })();
        match result {
            Ok(code) => std::process::exit(code),
            Err(err) => err,
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod unsupported {
    use std::ffi::OsString;
    use std::io;

    pub fn sweep_stale_relays() {}

    pub fn exec(_argv: impl Iterator<Item = OsString>) -> io::Error {
        io::Error::other("terminal TUI relay is unsupported on this platform")
    }
}

#[cfg(all(unix, any(test, feature = "test-support")))]
pub use unix::sweep_relays_in;
#[cfg(unix)]
pub use unix::{Relay, exec, sweep_stale_relays};
#[cfg(not(any(unix, windows)))]
pub use unsupported::{exec, sweep_stale_relays};
#[cfg(windows)]
pub use windows::{Relay, exec, sweep_stale_relays};

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(keep_inspector: bool) -> Payload {
        Payload {
            args: ["--no-warnings", "--inspect-brk=127.0.0.1:0", "-e", "1"]
                .map(OsString::from)
                .to_vec(),
            env: vec![
                ("NODE_OPTIONS".into(), "--inspect".into()),
                (LAUNCH_SOCKET.into(), r"\\.\pipe\leaked".into()),
                ("PATH".into(), "/usr/bin".into()),
            ],
            keep_inspector,
        }
    }

    /// The launcher runs under whichever hc started it: it follows the decision of the host that
    /// sent the payload, never its own environment (cli_command reads none).
    #[test]
    fn the_cli_command_follows_the_senders_decision() {
        let refused = cli_command(OsStr::new("node"), payload(false), std::iter::empty());
        assert_eq!(
            refused.get_args().collect::<Vec<_>>(),
            ["--no-warnings", "-e", "1"]
        );
        // env_clear: the child gets only what is set, and NODE_OPTIONS + LAUNCH_SOCKET are stripped.
        let has = |cmd: &std::process::Command, k: &str, v: Option<&str>| {
            cmd.get_envs()
                .any(|(n, val)| n == k && v.is_none_or(|want| val == Some(OsStr::new(want))))
        };
        assert!(!has(&refused, "NODE_OPTIONS", None));
        assert!(!refused.get_envs().any(|(n, _)| is_launch_socket_var(n)));
        assert!(has(&refused, "PATH", None));
        let kept = cli_command(OsStr::new("node"), payload(true), std::iter::empty());
        assert_eq!(kept.get_args().count(), 4);
        assert!(has(&kept, "NODE_OPTIONS", Some("--inspect")));
        assert!(!kept.get_envs().any(|(n, _)| is_launch_socket_var(n)));
    }

    #[test]
    fn a_payload_from_an_older_host_means_no_inspector() {
        let older: Payload = serde_json::from_str(r#"{"args":[],"env":[]}"#).unwrap();
        assert!(!older.keep_inspector);
    }

    #[test]
    fn read_payload_enforces_size_cap() {
        let valid = serde_json::to_vec(&payload(false)).unwrap();
        let parsed = read_payload(valid.as_slice()).unwrap();
        assert_eq!(parsed.args.len(), 4);

        let oversized = vec![b' '; MAX_PAYLOAD_BYTES + 16];
        let err = read_payload(oversized.as_slice()).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeded"));
    }

    #[test]
    fn pipe_sddl_matches_elevated_and_medium_integrity() {
        let sid = "S-1-5-21-100-200-300-1001";
        assert_eq!(
            pipe_sddl(sid, false),
            "D:P(A;;GA;;;SY)(A;;GA;;;S-1-5-21-100-200-300-1001)S:(ML;;NRNW;;;ME)"
        );
        assert_eq!(
            pipe_sddl(sid, true),
            "D:P(A;;GA;;;SY)(A;;GA;;;S-1-5-21-100-200-300-1001)S:(ML;;NRNW;;;HI)"
        );
    }

    #[test]
    fn read_payload_bounded_handles_zero_timeout_partial_stall_and_delayed_cancel() {
        use std::sync::atomic::AtomicUsize;

        // 1. Zero remaining timeout fails immediately without spawning or reading.
        struct PanicReader;
        impl Read for PanicReader {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                panic!("zero-timeout path must not read");
            }
        }
        let err = read_payload_bounded(PanicReader, Duration::ZERO, || {})
            .err()
            .unwrap();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);

        // 2. Inter-chunk stall: first chunk returns partial JSON, second call waits until
        // cancel_io wakes it (simulating delayed CancelIoEx arrival) -> returns TimedOut promptly.
        struct DelayedCancelReader {
            sent_partial: bool,
            cancel_calls: Arc<AtomicUsize>,
        }
        impl Read for DelayedCancelReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.sent_partial {
                    self.sent_partial = true;
                    let chunk = b"{\"args\":";
                    buf[..chunk.len()].copy_from_slice(chunk);
                    return Ok(chunk.len());
                }
                while self.cancel_calls.load(Ordering::Acquire) < 2 {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(io::Error::new(io::ErrorKind::Interrupted, "CancelIoEx"))
            }
        }
        let cancel_calls = Arc::new(AtomicUsize::new(0));
        let r = DelayedCancelReader {
            sent_partial: false,
            cancel_calls: Arc::clone(&cancel_calls),
        };
        let start = Instant::now();
        let err = read_payload_bounded(r, Duration::from_millis(30), move || {
            cancel_calls.fetch_add(1, Ordering::AcqRel);
        })
        .err()
        .unwrap();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(1));

        // 3. Valid payload succeeds cleanly.
        let valid = serde_json::to_vec(&payload(false)).unwrap();
        let parsed =
            read_payload_bounded(io::Cursor::new(valid), Duration::from_secs(1), || {}).unwrap();
        assert_eq!(parsed.args.len(), 4);
    }

    #[cfg(windows)]
    #[test]
    fn windows_spawn_cli_in_job_kills_child_when_job_handle_drops() {
        use std::io::BufRead as _;
        use std::os::windows::io::AsRawHandle as _;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn WaitForSingleObject(h: *mut std::ffi::c_void, ms: u32) -> u32;
        }
        let mut cmd = std::process::Command::new("cmd.exe");
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        cmd.args(["/C", "echo READY& ping -n 30 127.0.0.1 >NUL"]);
        cmd.stdin(std::process::Stdio::null());
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let (mut child, job) = windows::spawn_cli_in_job(&mut cmd).unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::BufReader::new(out).read_line(&mut s);
            let _ = tx.send(s);
        });
        let line = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(line.trim().starts_with("READY"));
        drop(job);
        // SAFETY: `child` keeps its process handle open until `wait()` returns.
        let rc = unsafe { WaitForSingleObject(child.as_raw_handle().cast(), 5_000) };
        assert_eq!(rc, 0);
        let _ = child.wait();
    }

    #[test]
    fn cli_command_strips_no_color_colorfgbg_and_fake_term_program_and_defaults_colorterm() {
        for k in ["TERM", "COLORTERM", "HC_SESSION"] {
            assert!(terminal_variable(OsStr::new(k)));
        }
        for k in STRIPPED_TERMINAL_ENV_KEYS {
            assert!(!terminal_variable(OsStr::new(k)));
        }
        let pairs = |v: &[(&str, &str)]| -> Vec<(OsString, OsString)> {
            v.iter().map(|(k, val)| (k.into(), val.into())).collect()
        };
        let envs_of = |env: &[(&str, &str)], term: &[(&str, &str)]| -> BTreeMap<_, _> {
            let p = Payload {
                args: vec![],
                env: pairs(env),
                keep_inspector: false,
            };
            cli_command(OsStr::new("codex"), p, pairs(term).into_iter())
                .get_envs()
                .filter_map(|(k, v)| Some((k.to_os_string(), v?.to_os_string())))
                .collect()
        };
        let dropped: Vec<_> = STRIPPED_TERMINAL_ENV_KEYS
            .into_iter()
            .map(|k| (k, "1"))
            .collect();
        let envs = envs_of(
            &dropped,
            &[
                ("TERM", "xterm-256color"),
                ("TERM_PROGRAM", "fake"),
                ("NO_COLOR", "1"),
            ],
        );
        for k in STRIPPED_TERMINAL_ENV_KEYS {
            assert!(!envs.contains_key(OsStr::new(k)));
        }
        assert_eq!(envs[OsStr::new("COLORTERM")], "truecolor");
        assert_eq!(envs[OsStr::new("TERM")], "xterm-256color");
        let kept = envs_of(&[("COLORTERM", "24bit")], &[("COLORTERM", "truecolor")]);
        assert_eq!(kept[OsStr::new("COLORTERM")], "24bit");
    }
}
