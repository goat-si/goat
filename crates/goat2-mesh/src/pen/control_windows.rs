//! The control socket on Windows. Pen listens there on an AF_UNIX socket too
//! (pen/internal/daemon/control.go:146-157) whose file's DACL admits only its user (state.RestrictFile,
//! pen/internal/state/private_windows.go:24-60). tokio has no AF_UNIX stream on Windows, so a socket2 socket
//! is connected and bridged to the caller's [ControlStream] by two threads, one per direction.
//!
//! The bridge lives as long as the caller's stream, plus a short grace for bytes the caller already wrote. The
//! socket is non-blocking and each thread waits on it with WSAPoll in short slices, checking whether the
//! caller dropped the stream: a blocked send on Windows is not ended by a shutdown from another handle, so a
//! node that stopped reading would otherwise hold the thread forever. After a drop the node-to-caller thread
//! stops at once; the caller-to-node thread still delivers what the caller wrote (a Unix socket has those
//! bytes in the kernel already) for up to SEND_GRACE, then half-closes. Shutting the stream down for writing
//! (a half-close) reaches the node as EOF and keeps the answer path open.

use std::io::{ErrorKind, Read as _, Write as _};
use std::net::Shutdown;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use socket2::{Domain, SockAddr, Socket, Type};
use tokio::io::{
    AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, DuplexStream, ReadBuf,
};

/// Bytes in flight per direction between the socket and the caller's stream.
const BRIDGE_BUFFER: usize = 64 * 1024;
/// How long a bridge thread waits on the socket before it looks whether the caller dropped the stream.
const POLL_SLICE_MS: i32 = 100;
/// How long after a drop the bytes the caller already wrote may take to reach a slow node.
const SEND_GRACE: Duration = Duration::from_secs(2);

/// The caller's end of a control connection on Windows.
pub struct ControlStream {
    inner: DuplexStream,
    /// When the caller dropped the stream; the bridge threads stop at their next poll slice (sending after
    /// SEND_GRACE).
    closed: Arc<OnceLock<Instant>>,
    /// Bridge threads still running for this connection.
    #[cfg(test)]
    threads: Arc<AtomicUsize>,
}

impl std::fmt::Debug for ControlStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlStream").finish_non_exhaustive()
    }
}

impl Drop for ControlStream {
    fn drop(&mut self) {
        let _ = self.closed.set(Instant::now());
    }
}

impl ControlStream {
    /// How many bridge threads of this connection are still running (tests check they end).
    #[cfg(test)]
    pub(super) fn bridge_threads(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.threads)
    }
}

impl AsyncRead for ControlStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for ControlStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// Counts one running bridge thread from before it is spawned until its closure ends or is dropped unrun.
struct ThreadSlot(Arc<AtomicUsize>);

impl ThreadSlot {
    fn take(threads: &Arc<AtomicUsize>) -> ThreadSlot {
        threads.fetch_add(1, Ordering::SeqCst);
        ThreadSlot(Arc::clone(threads))
    }
}

impl Drop for ThreadSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Waits until the socket is ready for `events`; Ok(false) once the caller dropped the stream `grace` ago.
fn wait(
    socket: &Socket,
    events: i16,
    closed: &OnceLock<Instant>,
    grace: Duration,
) -> std::io::Result<bool> {
    use std::os::windows::io::AsRawSocket as _;
    use windows_sys::Win32::Networking::WinSock::{
        SOCKET, SOCKET_ERROR, WSAGetLastError, WSAPOLLFD, WSAPoll,
    };
    loop {
        if closed.get().is_some_and(|at| at.elapsed() >= grace) {
            return Ok(false);
        }
        let mut fd = WSAPOLLFD {
            fd: socket.as_raw_socket() as SOCKET,
            events,
            revents: 0,
        };
        // SAFETY: one valid WSAPOLLFD for a socket this thread holds open.
        let n = unsafe { WSAPoll(&mut fd, 1, POLL_SLICE_MS) };
        if n == SOCKET_ERROR {
            // SAFETY: reads this thread's Winsock error right after the failed call.
            return Err(std::io::Error::from_raw_os_error(unsafe {
                WSAGetLastError()
            }));
        }
        if n > 0 {
            return Ok(true);
        }
    }
}

/// Writes all of `data` to the non-blocking socket; BrokenPipe when the node has not taken it SEND_GRACE after
/// the caller dropped the stream.
fn send_all(
    socket: &mut Socket,
    mut data: &[u8],
    closed: &OnceLock<Instant>,
) -> std::io::Result<()> {
    use windows_sys::Win32::Networking::WinSock::POLLWRNORM;
    while !data.is_empty() {
        match socket.write(data) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if !wait(socket, POLLWRNORM, closed, SEND_GRACE)? {
                    return Err(ErrorKind::BrokenPipe.into());
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Connects to the AF_UNIX socket at `path` and returns the caller's end of the bridge.
pub(super) async fn connect(path: &Path) -> std::io::Result<ControlStream> {
    let path = path.to_owned();
    let socket = tokio::task::spawn_blocking(move || -> std::io::Result<Socket> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.connect(&SockAddr::unix(&path)?)?;
        socket.set_nonblocking(true)?;
        Ok(socket)
    })
    .await
    .map_err(std::io::Error::other)??;
    bridge(socket)
}

fn bridge(socket: Socket) -> std::io::Result<ControlStream> {
    use windows_sys::Win32::Networking::WinSock::POLLRDNORM;
    let rt = tokio::runtime::Handle::current();
    let (caller, ours) = tokio::io::duplex(BRIDGE_BUFFER);
    let (mut from_caller, mut to_caller) = tokio::io::split(ours);
    let threads = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(OnceLock::new());
    let mut from_node = socket.try_clone()?;
    let mut to_node = socket.try_clone()?;
    let rt_in = rt.clone();
    let closed_in = Arc::clone(&closed);
    let slot = ThreadSlot::take(&threads);
    std::thread::Builder::new()
        .name("goat2-pen-control-in".into())
        .spawn(move || {
            let _slot = slot;
            let mut buf = vec![0u8; BRIDGE_BUFFER];
            loop {
                match from_node.read(&mut buf) {
                    // the node closed: the caller reads EOF
                    Ok(0) => break,
                    Ok(n) => {
                        if rt_in.block_on(to_caller.write_all(&buf[..n])).is_err() {
                            // the caller is gone: close, so the node drops what it holds for us
                            let _ = from_node.shutdown(Shutdown::Both);
                            return;
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        match wait(&from_node, POLLRDNORM, &closed_in, Duration::ZERO) {
                            Ok(true) => {}
                            // the caller dropped the stream, or the socket failed
                            Ok(false) | Err(_) => break,
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = rt_in.block_on(to_caller.shutdown());
        })?;
    let closed_out = Arc::clone(&closed);
    let slot = ThreadSlot::take(&threads);
    let out = std::thread::Builder::new()
        .name("goat2-pen-control-out".into())
        .spawn(move || {
            let _slot = slot;
            let mut buf = vec![0u8; BRIDGE_BUFFER];
            loop {
                match rt.block_on(from_caller.read(&mut buf)) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if send_all(&mut to_node, &buf[..n], &closed_out).is_err() {
                            break;
                        }
                    }
                }
            }
            // The caller's write side ended: the node reads EOF and ends what this connection held.
            let _ = to_node.shutdown(Shutdown::Write);
        });
    if let Err(e) = out {
        // the other thread is running: end it before giving up
        let _ = closed.set(Instant::now());
        let _ = socket.shutdown(Shutdown::Both);
        return Err(e);
    }
    Ok(ControlStream {
        inner: caller,
        closed,
        #[cfg(test)]
        threads,
    })
}

/// Pen's state.OwnerOnly (pen/internal/state/private_windows.go:62-94): the file's DACL has at least one ACE and
/// every ACE allows this process's user and nobody else. A missing DACL grants everyone everything. Unix relies
/// on the node folder's mode instead; on Windows the check keeps the host from handing a service key to a socket
/// another account made or can reach.
pub(super) fn owner_only(path: &Path) -> std::io::Result<bool> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        PSECURITY_DESCRIPTOR,
    };
    /// ACCESS_ALLOWED_ACE_TYPE (winnt.h).
    const ACCESS_ALLOWED: u8 = 0;

    let user = TokenUser::current()?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: wide is NUL-terminated; the out pointers are valid; sd is freed below with LocalFree, which
    // also frees dacl (it points into sd).
    let err = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }
    let verdict = (|| {
        if dacl.is_null() {
            return Ok(false);
        }
        // SAFETY: dacl is a valid ACL inside sd, which lives until LocalFree below.
        let count = unsafe { (*dacl).AceCount };
        for i in 0..u32::from(count) {
            let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
            // SAFETY: i < AceCount; GetAce points ace into the ACL.
            if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: every ACE starts with an ACE_HEADER; an ACCESS_ALLOWED one is an ACCESS_ALLOWED_ACE whose
            // SID starts at SidStart.
            let allowed_user = unsafe {
                (*ace.cast::<ACE_HEADER>()).AceType == ACCESS_ALLOWED
                    && EqualSid(
                        (&raw mut (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast(),
                        user.sid(),
                    ) != 0
            };
            if !allowed_user {
                return Ok(false);
            }
        }
        Ok(count > 0)
    })();
    // SAFETY: sd was allocated by GetNamedSecurityInfoW for this call.
    unsafe { LocalFree(sd) };
    verdict
}

/// This process's TOKEN_USER, kept in an 8-byte aligned buffer.
struct TokenUser {
    buf: Vec<u64>,
}

impl TokenUser {
    fn current() -> std::io::Result<TokenUser> {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::Security::{
            GetTokenInformation, TOKEN_QUERY, TokenUser as TokenUserClass,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the pseudo handle of the current process needs no closing; token is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut len = 0u32;
        // SAFETY: a size query with no buffer; it fails with ERROR_INSUFFICIENT_BUFFER and sets len.
        unsafe { GetTokenInformation(token, TokenUserClass, std::ptr::null_mut(), 0, &mut len) };
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: buf holds at least len bytes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUserClass,
                buf.as_mut_ptr().cast(),
                len,
                &mut len,
            )
        };
        let err = std::io::Error::last_os_error();
        // SAFETY: token came from OpenProcessToken above.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(err);
        }
        Ok(TokenUser { buf })
    }

    fn sid(&self) -> windows_sys::Win32::Security::PSID {
        // SAFETY: buf holds the TOKEN_USER GetTokenInformation wrote; its SID points into buf.
        unsafe {
            (*self
                .buf
                .as_ptr()
                .cast::<windows_sys::Win32::Security::TOKEN_USER>())
            .User
            .Sid
        }
    }
}
