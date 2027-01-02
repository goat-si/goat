//! One process-wide lock for child spawns and for making pipes and socketpairs.
//!
//! macOS has no `pipe2`, `SOCK_CLOEXEC` or `MSG_CMSG_CLOEXEC`: std, tokio and mio make a pipe or
//! socketpair and set close-on-exec in a second call. A child spawned on another thread in between
//! inherits that end and keeps it for its life (docs/backlog/P1.md, "macOS: new pipes and socketpairs
//! can leak into children spawned meanwhile"). std also makes a child's `Stdio::piped()` pipes inside
//! `Command::spawn` that way, so two spawns at once can leak into each other.
//!
//! Every child spawn runs inside [spawn_locked] and every pipe or socketpair is made inside
//! [create_locked] (or [unix_stream_pair]) until both ends are close-on-exec. [unix_connect] does
//! the same for the socket of a connection. Spawns take the lock exclusively (write), while
//! descriptor creations share it (read) so concurrent connects never block each other while still
//! excluding concurrent spawns. It protects only sites that use it: a spawn outside it can still
//! inherit a descriptor made inside it, and the other way round, until every site goes through it
//! (the `unlocked-spawns-and-pipes` ratchet in `scripts/lib/ratchet-source.ts` counts the rest).
//!
//! The lock is taken on every Unix, Linux included where std creates both atomically, so there is one
//! code path and the same proof runs on both. On other systems it is still taken (std on Windows
//! already serializes its own process creation, so this costs one uncontended mutex).
//!
//! Rules for callers: the closure runs synchronously and only spawns (or creates); never wait for the
//! child, read its output or `.await` inside it, and never call these from a `pre_exec` hook or any
//! other code that runs in a forked child. A nested call on the same thread panics: it would either
//! deadlock or spawn while a descriptor of its own is not yet close-on-exec.

use std::cell::Cell;
use std::io;
#[cfg(windows)]
use std::sync::Mutex;
use std::sync::{PoisonError, RwLock};
use std::time::Duration;

static LOCK: RwLock<()> = RwLock::new(());

thread_local! {
    static HELD: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as holding the lock; clears the mark when dropped, also during unwinding.
struct HeldMark;

impl HeldMark {
    fn enter(what: &str) -> Self {
        if HELD.with(|held| held.replace(true)) {
            panic!(
                "spawn_guard: nested {what} on a thread that already holds the spawn lock \
                 (spawn and create in separate, unnested calls)"
            );
        }
        HeldMark
    }
}

impl Drop for HeldMark {
    fn drop(&mut self) {
        HELD.with(|held| held.set(false));
    }
}

/// Runs `spawn` (one child spawn and nothing else) while no other thread spawns a child or makes a
/// pipe or socketpair through this module.
pub fn spawn_locked<T>(spawn: impl FnOnce() -> T) -> T {
    let _mark = HeldMark::enter("spawn_locked");
    // Exclusive write lock: excludes concurrent spawns and concurrent descriptor creations.
    let _guard = LOCK.write().unwrap_or_else(PoisonError::into_inner);
    spawn()
}

/// Windows `CREATE_NO_WINDOW`: a console child gets a console of its own with no window, and its own
/// console children inherit that hidden console.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Windows `CREATE_SUSPENDED`: the child's primary thread waits until it is resumed, so a caller
/// can put the child in a job before it runs (`windows_job::resume_suspended`).
pub const CREATE_SUSPENDED: u32 = 0x0000_0004;

/// GOAT never opens a terminal window on Windows (owner rule 2026-12-07): every background child is
/// started with [CREATE_NO_WINDOW]. Without it, a child of a host that has no console (the desktop
/// app starts it detached) gets a new console, which Windows 11 shows as an empty Windows Terminal
/// window, one per git call. `DETACHED_PROCESS` is no substitute: such a child has no console at
/// all, so each of its own console children opens a window again. Terminals the person uses run
/// inside GOAT (herdr-core's pseudoconsoles). A no-op on every other OS.
///
/// `creation_flags` replaces the flags set before: a site that needs more flags passes them to
/// [NoConsoleWindow::no_console_window_with].
pub trait NoConsoleWindow {
    /// Starts the child with [CREATE_NO_WINDOW] on Windows.
    fn no_console_window(&mut self) -> &mut Self {
        self.no_console_window_with(0)
    }
    /// Starts the child with [CREATE_NO_WINDOW] and `flags` on Windows.
    fn no_console_window_with(&mut self, flags: u32) -> &mut Self;
}

impl NoConsoleWindow for std::process::Command {
    #[cfg_attr(not(windows), allow(unused_variables))]
    fn no_console_window_with(&mut self, flags: u32) -> &mut Self {
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(self, CREATE_NO_WINDOW | flags);
        self
    }
}

impl NoConsoleWindow for tokio::process::Command {
    #[cfg_attr(not(windows), allow(unused_variables))]
    fn no_console_window_with(&mut self, flags: u32) -> &mut Self {
        #[cfg(windows)]
        self.creation_flags(CREATE_NO_WINDOW | flags);
        self
    }
}

/// Runs `create` (making a pipe or socketpair, up to close-on-exec on every end) while no other
/// thread spawns a child through this module. Shared read lock lets concurrent pipe/socket
/// creations run in parallel without contending on each other.
pub fn create_locked<T>(create: impl FnOnce() -> T) -> T {
    let _mark = HeldMark::enter("create_locked");
    let _guard = LOCK.read().unwrap_or_else(PoisonError::into_inner);
    create()
}

/// A connected Unix socket pair whose ends are both close-on-exec before any guarded spawn can run.
#[cfg(unix)]
pub fn unix_stream_pair() -> std::io::Result<(
    std::os::unix::net::UnixStream,
    std::os::unix::net::UnixStream,
)> {
    create_locked(std::os::unix::net::UnixStream::pair)
}

/// A connection to the Unix socket at path, close-on-exec before any guarded spawn can run. tokio's own
/// UnixStream::connect makes the socket outside the lock, and a child spawned meanwhile keeps the connection open.
///
/// A spawn that hangs holds the lock. The wait for it is off the runtime, so the deadline of the caller still counts.
#[cfg(unix)]
pub async fn unix_connect(
    path: impl AsRef<std::path::Path>,
) -> std::io::Result<tokio::net::UnixStream> {
    let socket = tokio::task::spawn_blocking(|| create_locked(tokio::net::UnixSocket::new_stream));
    let socket = socket.await.map_err(std::io::Error::other)??;
    socket.connect(path).await
}

/// tokio's `Command::output()` with the spawn under the lock: stdout and stderr piped (overriding what
/// the caller set, as tokio does), the child spawned now and the output collected by the returned future,
/// outside the lock. A spawn error comes out of the future, as from tokio.
pub fn tokio_output(
    cmd: &mut tokio::process::Command,
) -> impl Future<Output = std::io::Result<std::process::Output>> + use<> {
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let child = spawn_locked(|| cmd.spawn());
    async move { child?.wait_with_output().await }
}

/// [tokio_output] for a command that must leave nothing behind when it is stopped: dropping the
/// future (a timeout does) ends everything the command started, where `kill_on_drop` alone ends one
/// process. On Unix that is the process group it gets here, on Windows its job. What it leaves
/// running after its own exit goes on.
pub fn tokio_output_in_tree(
    cmd: &mut tokio::process::Command,
) -> impl Future<Output = std::io::Result<std::process::Output>> + use<> {
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    cmd.process_group(0);
    let spawned = ProcessTree::spawn(cmd, |cmd| spawn_locked(|| cmd.spawn()));
    let spawned = spawned.map(|(child, tree)| (crate::GroupGuard::new(child.id()), child, tree));
    async move {
        let (mut group, child, tree) = spawned?;
        let on_exit = move || {
            group.disarm();
            tree.release();
        };
        output_until_exit(child, on_exit).await
    }
}

/// `child`'s status and all its output, as tokio's `wait_with_output`, with `on_exit` run as soon as it
/// exited: its output may stay open longer, held by something it started.
async fn output_until_exit(
    mut child: tokio::process::Child,
    on_exit: impl FnOnce(),
) -> std::io::Result<std::process::Output> {
    use tokio::io::AsyncReadExt;
    async fn read_all(
        stream: Option<impl tokio::io::AsyncRead + Unpin>,
    ) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        if let Some(mut stream) = stream {
            stream.read_to_end(&mut out).await?;
        }
        Ok(out)
    }
    child.stdin.take();
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let leader = async {
        let status = child.wait().await;
        on_exit();
        status
    };
    // As tokio's: the first error ends the wait (a failed read does not wait for the child).
    let (status, stdout, stderr) = tokio::try_join!(leader, read_all(stdout), read_all(stderr))?;
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

/// tokio's `Command::status()` with the spawn under the lock: the stdio the caller set, the child
/// spawned now; the returned future closes the child's stdio handles and waits, outside the lock.
pub fn tokio_status(
    cmd: &mut tokio::process::Command,
) -> impl Future<Output = std::io::Result<std::process::ExitStatus>> + use<> {
    let child = spawn_locked(|| cmd.spawn());
    async move {
        let mut child = child?;
        // As tokio does: no deadlock on a pipe the child waits for while we wait for the child.
        child.stdin.take();
        child.stdout.take();
        child.stderr.take();
        child.wait().await
    }
}

/// Pauses before each retry of a spawn that failed with ETXTBSY. [retry_text_busy] makes at most
/// `TEXT_BUSY_PAUSES.len() + 1` attempts.
const TEXT_BUSY_PAUSES: [Duration; 2] = [Duration::ZERO, Duration::from_millis(5)];

/// Linux `ETXTBSY` ("Text file busy") can occur when tests or installs and wrappers write
/// an executable in the host process. Even after the writer closes its handle, a child forked
/// by another host thread while the file was open can retain the write fd until it execs.
/// The race cannot be closed in-process without a lock taken by every spawner (tokio, std,
/// and other crates). Retry after a yield and then a short pause; return other errors at once.
/// Only Linux refuses exec of a file open for writing; elsewhere the first result is final.
fn retry_text_busy<T>(
    mut attempt: impl FnMut() -> io::Result<T>,
    mut pause: impl FnMut(Duration),
) -> io::Result<T> {
    for wait in TEXT_BUSY_PAUSES {
        match attempt() {
            Err(error) if is_text_busy(&error) => pause(wait),
            done => return done,
        }
    }
    attempt()
}

fn is_text_busy(error: &io::Error) -> bool {
    #[cfg(unix)]
    return error.raw_os_error() == Some(libc::ETXTBSY);
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

/// Spawns `command`, again after a short pause while its program is busy ([retry_text_busy]). Each
/// attempt takes the spawn lock on its own, so the child's stdio pipes are made under it and no
/// pause holds it.
pub fn spawn_retrying_text_busy(
    command: &mut tokio::process::Command,
) -> io::Result<tokio::process::Child> {
    let pause = |wait: Duration| {
        if wait.is_zero() {
            std::thread::yield_now();
        } else {
            std::thread::sleep(wait);
        }
    };
    retry_text_busy(|| spawn_locked(|| command.spawn()), pause)
}

/// How [signal_group] ends a process group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupSignal {
    Term,
    Kill,
}

/// The `kill(2)` target of a child's process group. None for an id no child can lead: 0 would mean
/// the host's own group, 1 every process this user may signal, and one past `pid_t` some other process.
#[cfg(unix)]
fn group_target(pgid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pgid)
        .ok()
        .filter(|pgid| *pgid > 1)
        .map(|pgid| -pgid)
}

/// Signals every process of the group `pgid`. False when the group no longer exists: its id may be
/// reused from then on and must not be signalled again.
#[cfg(unix)]
pub fn signal_group(pgid: u32, signal: GroupSignal) -> bool {
    let signal = match signal {
        GroupSignal::Term => libc::SIGTERM,
        GroupSignal::Kill => libc::SIGKILL,
    };
    group_target(pgid).is_some_and(|target| {
        // SAFETY: plain syscall on a child's group id.
        let sent = unsafe { libc::kill(target, signal) } == 0;
        sent || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    })
}

/// Whether `kill(target, 0)` finds a process, also one this user may not signal.
#[cfg(unix)]
fn signal_target_exists(target: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks existence and delivers nothing.
    let found = unsafe { libc::kill(target, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Whether any process of the group `pgid` still exists (for a group id held elsewhere, after its
/// child was dropped). Windows cannot tell and answers false.
pub fn group_exists(pgid: u32) -> bool {
    #[cfg(unix)]
    return group_target(pgid).is_some_and(signal_target_exists);
    #[cfg(not(unix))]
    {
        let _ = pgid;
        false
    }
}

/// Whether the process `pid` still exists. Windows cannot tell and answers true, as does an id past
/// `pid_t`, so a caller never removes what a live process may own.
pub fn process_exists(pid: u32) -> bool {
    #[cfg(unix)]
    return pid != 0 && libc::pid_t::try_from(pid).map_or(true, signal_target_exists);
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// Sum of the resident memory of every live member of the group `pgid`, in bytes. 0 when the group
/// is gone. Uses `/bin/ps -A -o pgid=,rss=` (KiB on macOS and Linux). Unsupported on Windows.
pub fn group_rss_bytes(pgid: u32) -> io::Result<u64> {
    #[cfg(unix)]
    {
        let mut ps = std::process::Command::new("/bin/ps");
        ps.args(["-A", "-o", "pgid=,rss="])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let output = spawn_locked(|| ps.spawn())?.wait_with_output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!("ps failed: {}", output.status)));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut total_kib: u64 = 0;
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let (Some(group), Some(rss)) = (fields.next(), fields.next()) else {
                continue;
            };
            if group.parse::<u32>().ok() == Some(pgid) {
                total_kib += rss.parse::<u64>().unwrap_or(0);
            }
        }
        Ok(total_kib * 1024)
    }
    #[cfg(not(unix))]
    {
        let _ = pgid;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "group memory is measured on unix only",
        ))
    }
}

/// A helper owned by one caller. Dropping it terminates the child. On Windows
/// a non-inheritable job also ends its process tree if the host exits abruptly.
pub struct OwnedChild {
    child: tokio::process::Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

impl OwnedChild {
    pub fn spawn(command: &mut tokio::process::Command) -> std::io::Result<Self> {
        command.kill_on_drop(true);
        #[cfg(windows)]
        command.no_console_window_with(CREATE_SUSPENDED);
        let child = spawn_locked(|| command.spawn())?;
        #[cfg(windows)]
        let job = crate::windows_job::own_before_resume(&child)?;
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: job,
        })
    }
}

impl std::ops::Deref for OwnedChild {
    type Target = tokio::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

impl std::ops::DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

/// The process tree of a provider child that keeps its own `tokio::process::Child` (Unix callers
/// end it with a process group; there this holds nothing). On Windows a kill-on-close job holds the
/// child and everything it starts, so a Stop, timeout, cancel or drop ends npm lifecycle scripts, MCP
/// servers and other descendants, not only the direct child (docs/design/windows-landmine-audit.md
/// WA-3, fuck-powershell kill-hits-one-pid-or-the-whole-tree). Clones share the one job, so a
/// killer held by another task can end the tree while the owner waits.
#[derive(Clone, Debug, Default)]
pub struct ProcessTree {
    #[cfg(windows)]
    job: std::sync::Arc<Mutex<Option<std::os::windows::io::OwnedHandle>>>,
    /// The processes [Self::terminate] told to end.
    #[cfg(windows)]
    ending: std::sync::Arc<Mutex<Vec<crate::windows_process::Watch>>>,
}

impl ProcessTree {
    /// Spawn `command` through `spawn` (under the caller's spawn lock) with its whole tree owned.
    /// Windows: the child starts suspended, joins the job, then resumes, so nothing it starts
    /// escapes; `kill_on_drop` makes a failure here end the child too.
    pub fn spawn(
        command: &mut tokio::process::Command,
        spawn: impl FnOnce(&mut tokio::process::Command) -> std::io::Result<tokio::process::Child>,
    ) -> std::io::Result<(tokio::process::Child, Self)> {
        command.kill_on_drop(true);
        #[cfg(windows)]
        command.no_console_window_with(CREATE_SUSPENDED);
        let child = spawn(command)?;
        #[cfg(windows)]
        let job = crate::windows_job::own_before_resume(&child)?;
        Ok((
            child,
            Self {
                #[cfg(windows)]
                job: std::sync::Arc::new(Mutex::new(Some(job))),
                #[cfg(windows)]
                ending: std::sync::Arc::default(),
            },
        ))
    }

    /// [Self::spawn] for a std command. std has no `kill_on_drop`, so a failure here ends the child
    /// itself, and a caller that stops early kills and waits for it.
    pub fn spawn_std(
        command: &mut std::process::Command,
        spawn: impl FnOnce(&mut std::process::Command) -> std::io::Result<std::process::Child>,
    ) -> std::io::Result<(std::process::Child, Self)> {
        #[cfg(windows)]
        {
            command.no_console_window_with(CREATE_SUSPENDED);
            let mut child = spawn(command)?;
            match crate::windows_job::own_std_before_resume(&child) {
                Ok(job) => Ok((
                    child,
                    Self {
                        job: std::sync::Arc::new(Mutex::new(Some(job))),
                        ending: std::sync::Arc::default(),
                    },
                )),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    Err(error)
                }
            }
        }
        #[cfg(not(windows))]
        Ok((spawn(command)?, Self::default()))
    }

    /// End every process in the tree now: on Windows close the job's only handle (kill on close);
    /// elsewhere nothing (the caller's process group does it).
    pub fn close(&self) {
        #[cfg(windows)]
        self.job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// Give the tree up without ending it, once its leader exited by itself: what it left running
    /// on purpose (a git daemon) goes on, as after `GroupGuard::disarm` on Unix.
    pub fn release(&self) {
        #[cfg(windows)]
        if let Some(job) = self
            .job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            crate::windows_job::release(job);
        }
    }

    /// End every process in the tree and keep the job, so [Self::alive] tells when the last one is
    /// gone (Windows; elsewhere nothing, as [Self::close]).
    pub fn terminate(&self) {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::TerminateJobObject;
            let job = self.job.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(job) = job.as_ref() {
                // Watched before they are told to end: from then on the job no longer lists them,
                // though Windows may still be closing their files.
                self.ending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .extend(crate::windows_job::watch_members(job));
                // SAFETY: the job handle is open while the lock is held.
                unsafe { TerminateJobObject(job.as_raw_handle(), 1) };
            }
        }
    }

    /// Kill `child` now and close the tree.
    pub fn kill(&self, child: &mut tokio::process::Child) {
        self.close();
        let _ = child.start_kill();
    }

    /// Whether any process of the tree still runs: `Some` on Windows while the job is open (a
    /// leader that exited can leave a grandchild) or a process [Self::terminate] ended is not gone
    /// yet, `None` when nothing tells (Unix, or closed).
    pub fn alive(&self) -> Option<bool> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::{
                JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation,
                QueryInformationJobObject,
            };
            let job = self.job.lock().unwrap_or_else(PoisonError::into_inner);
            let ending = self.ending.lock().unwrap_or_else(PoisonError::into_inner);
            if ending.iter().any(|process| !process.gone()) {
                return Some(true);
            }
            let job = job.as_ref()?;
            // SAFETY: plain data; the call only writes into it.
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: the job handle is open while the lock is held; info is correctly sized.
            let ok = unsafe {
                QueryInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    std::mem::size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                )
            };
            (ok != 0).then_some(info.ActiveProcesses > 0)
        }
        #[cfg(not(windows))]
        None
    }

    /// `child`'s status and all its output, as tokio's `wait_with_output`, except that the tree is
    /// closed as soon as `child` exits: a descendant that inherited stdout or stderr (an npm
    /// lifecycle script) would otherwise keep the pipes open and the read waiting (Windows;
    /// elsewhere the same as tokio's).
    pub async fn wait_with_output(
        self,
        child: tokio::process::Child,
    ) -> std::io::Result<std::process::Output> {
        output_until_exit(child, move || self.close()).await
    }
}
#[cfg(test)]
mod tests {
    use super::{create_locked, spawn_locked};
    #[cfg(unix)]
    use super::{tokio_output, tokio_status};

    #[test]
    fn a_nested_call_panics_and_the_thread_can_lock_again() {
        let nested = std::panic::catch_unwind(|| create_locked(|| spawn_locked(|| ())));
        assert!(nested.is_err(), "a nested call must panic");
        assert_eq!(spawn_locked(|| 7), 7, "the mark is cleared after the panic");
    }

    /// A connection ends at its deadline although a spawn that hangs holds the lock.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_connection_keeps_its_deadline_while_the_lock_is_held() {
        use super::unix_connect;
        use std::time::Duration;
        let nowhere = "/nonexistent/goat2-spawn-guard";
        let (holds, held) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            spawn_locked(|| {
                holds.send(()).unwrap();
                let _ = released.recv_timeout(Duration::from_secs(5));
            });
        });
        held.await.unwrap();
        let connection = tokio::time::timeout(Duration::from_millis(50), unix_connect(nowhere));
        assert!(connection.await.is_err(), "it waited for the lock");
        drop(release);
        holder.join().unwrap();
        let error = unix_connect(nowhere).await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    /// Same results as tokio's output()/status(): both streams captured even when the caller nulled
    /// stderr, the exit status, and a spawn error delivered by the future.
    #[cfg(unix)]
    #[tokio::test]
    async fn tokio_output_and_status_match_tokio() {
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.args(["-c", "echo out; echo err >&2; exit 3"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let out = tokio_output(&mut cmd).await.expect("output");
        assert_eq!(out.stdout, b"out\n");
        assert_eq!(out.stderr, b"err\n");
        assert_eq!(out.status.code(), Some(3));

        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.args(["-c", "exit 4"])
            .stdout(std::process::Stdio::piped());
        assert_eq!(
            tokio_status(&mut cmd).await.expect("status").code(),
            Some(4)
        );

        let mut missing = tokio::process::Command::new("/nonexistent/goat2-spawn-guard");
        let error = tokio_output(&mut missing).await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(tokio_status(&mut missing).await.is_err());
    }

    /// Stopping a command ends what it started, also what does not listen to SIGTERM. What a finished one left goes on.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_stopped_command_takes_what_it_started_along() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let limit = std::time::Duration::from_secs(10);
        for (then, is_stopped) in [("wait", true), ("exit", false)] {
            let (near, far) = super::unix_stream_pair().unwrap();
            near.set_nonblocking(true).unwrap();
            let mut near = tokio::net::UnixStream::from_std(near).unwrap();
            // cat sends back what it gets, and ends when this side closes.
            let script =
                format!("exec 3<&0; (trap '' TERM; echo >&3; exec cat <&3 >&3 2>&3) & {then}");
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.args(["-c", &script])
                .stdin(std::os::fd::OwnedFd::from(far));
            let output = super::tokio_output_in_tree(&mut cmd);
            drop(cmd);
            let started = tokio::time::timeout(limit, near.read_u8()).await;
            started.expect("it did not start").unwrap();
            if is_stopped {
                drop(output);
            } else {
                let output = tokio::time::timeout(limit, output).await;
                assert!(output.expect("it did not end").unwrap().status.success());
                near.write_u8(7).await.unwrap();
            }
            // The end of the connection comes when no process holds its other side.
            let next = tokio::time::timeout(limit, near.read_u8()).await;
            let next = next.expect("it outlived the command that started it");
            assert_eq!(next.ok(), (!is_stopped).then_some(7));
        }
    }

    /// The closures replace both the spawn and the pause, so no real fork races here.
    #[cfg(unix)]
    #[test]
    fn a_spawn_refused_with_text_busy_is_retried_a_bounded_number_of_times() {
        use super::{TEXT_BUSY_PAUSES, retry_text_busy};
        use std::io;
        let text_busy = || io::Error::from_raw_os_error(libc::ETXTBSY);
        // Busy twice, then the exec goes through: the third attempt succeeds.
        let (mut attempts, mut pauses) = (0, Vec::new());
        let result = retry_text_busy(
            || {
                attempts += 1;
                if attempts <= 2 {
                    Err(text_busy())
                } else {
                    Ok(attempts)
                }
            },
            |wait| pauses.push(wait),
        );
        assert_eq!(result.unwrap(), 3);
        assert_eq!(pauses, TEXT_BUSY_PAUSES);

        // Still busy after every retry: the ETXTBSY error comes back, no further attempt.
        let mut attempts = 0;
        let error = retry_text_busy(
            || -> io::Result<()> {
                attempts += 1;
                Err(text_busy())
            },
            |_| {},
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
        assert_eq!(attempts, TEXT_BUSY_PAUSES.len() + 1);

        // Any other error is final at once.
        let mut attempts = 0;
        let error = retry_text_busy(
            || -> io::Result<()> {
                attempts += 1;
                Err(io::Error::from(io::ErrorKind::NotFound))
            },
            |_| panic!("no pause for a missing program"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(attempts, 1);
    }

    /// 0, 1 and ids past pid_t would reach the host's own group, every process or a stranger.
    #[cfg(unix)]
    #[test]
    fn group_ids_no_child_can_lead_are_never_signalled() {
        for pgid in [0, 1, i32::MAX as u32 + 1, u32::MAX] {
            assert_eq!(super::group_target(pgid), None, "{pgid}");
            assert!(!super::group_exists(pgid), "{pgid}");
        }
        assert_eq!(super::group_target(4321), Some(-4321));
        assert!(!super::process_exists(0));
        assert!(super::process_exists(std::process::id()));
        assert!(
            super::process_exists(u32::MAX),
            "cannot tell, so it counts as alive"
        );
    }

    /// A std child in a tree that starts a long-lived ping, exits and names it.
    #[cfg(windows)]
    fn left_running() -> (super::ProcessTree, u32) {
        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Start-Process ping.exe -ArgumentList '-n','60','127.0.0.1' -WindowStyle Hidden -PassThru).Id",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped());
        let (child, tree) =
            super::ProcessTree::spawn_std(&mut cmd, |c| spawn_locked(|| c.spawn())).expect("spawn");
        let out = child.wait_with_output().expect("output");
        let pid = String::from_utf8_lossy(&out.stdout);
        (tree, pid.trim().parse().expect("ping's process id"))
    }

    #[cfg(windows)]
    fn ends(pid: u32) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while crate::windows_process::is_alive(pid) {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        true
    }

    #[cfg(windows)]
    #[test]
    fn a_released_tree_goes_on_and_a_closed_one_ends() {
        let (tree, pid) = left_running();
        assert_eq!(tree.alive(), Some(true));
        tree.release();
        assert_eq!(tree.alive(), None);
        drop(tree);
        assert!(!ends(pid), "release ended what the child left running");
        assert!(crate::windows_process::terminate_if(pid, |_| true));

        let (tree, pid) = left_running();
        tree.close();
        assert!(ends(pid), "close left a process running");
    }

    #[cfg(windows)]
    #[test]
    fn a_terminated_tree_tells_when_it_is_empty() {
        let (tree, pid) = left_running();
        let ping = crate::windows_process::Watch::open(pid).expect("watch ping");
        tree.terminate();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while tree.alive() == Some(true) {
            assert!(std::time::Instant::now() < deadline, "the tree never ended");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(
            ping.gone(),
            "the tree read as empty before its process was gone"
        );
        assert_eq!(tree.alive(), Some(false));
    }

    /// Native Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) proof: a child spawned
    /// through `ProcessTree::spawn` starts a grandchild process; closing the `ProcessTree`
    /// immediately reaps BOTH the child and the grandchild with zero orphans.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_process_tree_job_object_reaps_grandchild_on_close() {
        use tokio::io::{AsyncBufReadExt, BufReader};

        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$p = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','60','127.0.0.1' -WindowStyle Hidden -PassThru; [Console]::Out.WriteLine($p.Id); [Console]::Out.Flush(); Start-Sleep -Seconds 60",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());

        let (mut child, tree) = super::ProcessTree::spawn(&mut cmd, |c| spawn_locked(|| c.spawn()))
            .expect("spawn powershell in ProcessTree");
        let child_pid = child.id().expect("child pid");
        let stdout = child.stdout.take().expect("child stdout");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_line(&mut line),
        )
        .await
        .expect("timed out waiting for grandchild pid")
        .expect("read grandchild pid");
        let grandchild_pid: u32 = line.trim().parse().expect("numeric grandchild pid");

        assert!(
            crate::windows_process::is_alive(child_pid),
            "child {child_pid} should be alive before tree close"
        );
        assert!(
            crate::windows_process::is_alive(grandchild_pid),
            "grandchild {grandchild_pid} should be alive before tree close"
        );
        assert_eq!(tree.alive(), Some(true));

        // Closing the Job Object handle must terminate both child and grandchild.
        tree.close();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while (crate::windows_process::is_alive(child_pid)
            || crate::windows_process::is_alive(grandchild_pid))
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let _ = child.wait().await;
        assert!(
            !crate::windows_process::is_alive(child_pid),
            "child {child_pid} must be reaped when Job Object closes"
        );
        assert!(
            !crate::windows_process::is_alive(grandchild_pid),
            "grandchild {grandchild_pid} must be reaped when Job Object closes"
        );
    }
}
