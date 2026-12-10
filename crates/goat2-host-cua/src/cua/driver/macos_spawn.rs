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
        let rc = unsafe { libc::posix_spawn_file_actions_addchdir_np(&mut self.0, cwd.as_ptr()) };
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

mod lifecycle;
pub(super) use lifecycle::ChildLifecycle;
use lifecycle::*;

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
pub(super) fn make_atomic_cloexec_pipe_for_test(dir: &Path) -> std::io::Result<(OwnedFd, OwnedFd)> {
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
    ) -> impl std::future::Future<Output = Option<RxJsonRpcMessage<RoleClient>>> + Send {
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
    let overlay_child = ensure_fd_at_least(OwnedFd::from(overlay_child_stream), CHILD_MIN_SRC_FD)?;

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

    let stdin_tx = tokio::net::unix::pipe::Sender::from_owned_fd(stdin_w).inspect_err(|_| {
        kill_unreaped_child_group(child_pid);
        reap_blocking(child_pid);
    })?;
    let stdout_rx = spawn_fifo_async_reader(stdout_r, "cua-helper-stdout").inspect_err(|_| {
        kill_unreaped_child_group(child_pid);
        reap_blocking(child_pid);
    })?;
    let stderr_rx = spawn_fifo_async_reader(stderr_r, "cua-helper-stderr").inspect_err(|_| {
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
