//! `lazy-stdio`: starts a user-configured stdio MCP server only when a session first needs it and stops it after an
//! idle window (PERF-P0-09, docs/design/devlog/2026-12-08-perf-p0-09-mcp-lazy-spawn.md).
//!
//! The provider launches this proxy where it launched the server before (one proxy per session and server; nothing is
//! shared). The proxy answers `initialize` and the first page of `tools/list` from a schema cache the host names,
//! starts the real server on the first other request (replaying the client's own `initialize`), and stops the
//! server's whole process group after [LazyStdioConfig::idle] with nothing in flight. It never logs message content.
//!
//! Each server runs in a process group led by a small reaper (`lazy-reaper`) that starts first and holds the read end
//! of a pipe only the proxy writes: when the proxy dies for any reason (SIGKILL included) the pipe closes and the
//! reaper stops the group, so no server outlives its session.
//!
//! Both directions are written by their own tasks; the event loop never waits on a pipe. When a peer stops reading,
//! the loop stops reading the other side (backpressure) but keeps serving timers and shutdown.

#![cfg(unix)]

mod io;
mod proxy;
mod routing;
mod state;

use crate::tool_preflight::ToolIndex;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::{OsStr, OsString},
    future::Future,
    io as std_io,
    os::fd::{FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, atomic::AtomicBool, atomic::Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, BufReader},
    process::{Child, Command},
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc},
    time::Instant,
};

use self::io::{
    Line, MAX_LINE_BYTES, MAX_PENDING_BYTES, Outbox, READ_AHEAD_LINES, budget, read_line,
    sleep_until_opt,
};
use self::proxy::{ChildEvent, Phase, Proxy, Running};
pub use self::state::MAX_CACHE_BYTES;
use self::state::{Cache, load_quarantine_state};

/// Idle window after which a server with nothing in flight is stopped (`MCP_LAZY_IDLE_RECLAIM_SECS` on the host).
pub const DEFAULT_IDLE: Duration = Duration::from_secs(120);
/// A server must answer `initialize` (replayed or the client's own) within this time.
pub const DEFAULT_START_TIMEOUT: Duration = Duration::from_secs(60);
/// Non-blocking startup grace reply window for first-run `npx`/`uvx` package downloads so callers
/// are not blocked while the package downloads in the background.
pub const DEFAULT_PACKAGE_STARTUP_GRACE: Duration = Duration::from_secs(8);
/// Time between SIGTERM and SIGKILL when a server's process group is stopped.
pub const DEFAULT_STOP_GRACE: Duration = Duration::from_secs(3);
/// A cancelled request still protects its server from reclaim for this long, or until it is answered.
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(30);
/// First wait after a failed start or crash; doubles per failure up to [DEFAULT_BACKOFF_MAX].
pub const DEFAULT_BACKOFF_BASE: Duration = Duration::from_secs(1);
pub const DEFAULT_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Maximum crashes allowed within [DEFAULT_CRASH_WINDOW] before quarantining the server fail-closed.
pub const DEFAULT_MAX_CRASHES_IN_WINDOW: usize = 5;
/// Rolling crash window (10 minutes) for the fail-closed quarantine cap.
pub const DEFAULT_CRASH_WINDOW: Duration = Duration::from_secs(600);
/// The reaper must report that it is ready within this time.
const REAPER_READY_TIMEOUT: Duration = Duration::from_secs(10);
/// How long queued replies may take to reach the client when the proxy exits.
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// How to run one lazily started server.
#[derive(Debug, Clone)]
pub struct LazyStdioConfig {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub idle: Duration,
    /// Schema cache record (named by the host from a keyed digest of the launch); None = no cache.
    pub cache_path: Option<PathBuf>,
    pub start_timeout: Duration,
    /// Non-blocking grace reply window for first-run `npx`/`uvx` package downloads (default 8 s).
    pub package_startup_grace: Duration,
    pub stop_grace: Duration,
    pub cancel_grace: Duration,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    /// Maximum crashes inside [Self::crash_window] before quarantining fail-closed (default 5).
    pub max_crashes: usize,
    /// Rolling window for counting crashes toward quarantine (default 600 s).
    pub crash_window: Duration,
    /// Clear any persisted quarantine state for [Self::cache_path] before starting (explicit manual restart).
    pub reset_quarantine: bool,
    /// Configured MCP server name for event spool attribution.
    pub server_name: Option<String>,
    /// Optional bounded NDJSON event spool file (`<dataDir>/cache/mcp-lazy/mcp-events.jsonl`).
    pub events_spool: Option<PathBuf>,
    /// Lists of many tools go to the client in the short form of [crate::tool_catalog].
    pub short_lists: bool,
    /// The reaper command (this binary with `lazy-reaper`); it leads the server's process group.
    pub reaper_program: PathBuf,
    pub reaper_args: Vec<OsString>,
}

impl LazyStdioConfig {
    pub fn new(program: OsString, args: Vec<OsString>, reaper_program: PathBuf) -> Self {
        Self {
            program,
            args,
            idle: DEFAULT_IDLE,
            cache_path: None,
            start_timeout: DEFAULT_START_TIMEOUT,
            package_startup_grace: DEFAULT_PACKAGE_STARTUP_GRACE,
            stop_grace: DEFAULT_STOP_GRACE,
            cancel_grace: DEFAULT_CANCEL_GRACE,
            backoff_base: DEFAULT_BACKOFF_BASE,
            backoff_max: DEFAULT_BACKOFF_MAX,
            max_crashes: DEFAULT_MAX_CRASHES_IN_WINDOW,
            crash_window: DEFAULT_CRASH_WINDOW,
            reset_quarantine: false,
            server_name: None,
            events_spool: None,
            short_lists: false,
            reaper_program,
            reaper_args: Vec::new(),
        }
    }
}

/// Runs the proxy until client EOF, an unidentifiable oversized client frame or shutdown, then stops the server.
pub async fn run_lazy_stdio<R, W, S>(
    cfg: LazyStdioConfig,
    input: R,
    output: W,
    shutdown: S,
) -> std_io::Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    S: Future<Output = ()>,
{
    // Every line a reader holds for the loop takes its size from a byte budget, released once the loop handled it,
    // so read-ahead never exceeds MAX_PENDING_BYTES per direction (plus the one line being read).
    let client_budget = Arc::new(Semaphore::new(MAX_PENDING_BYTES));
    let (client_tx, mut client_rx) =
        mpsc::channel::<(Line, Option<OwnedSemaphorePermit>)>(READ_AHEAD_LINES);
    let client_reader = tokio::spawn(async move {
        let mut reader = BufReader::new(input);
        loop {
            let line = read_line(&mut reader, MAX_LINE_BYTES)
                .await
                .unwrap_or(Line::Eof);
            let permit = match &line {
                Line::Data(bytes) => match budget(&client_budget, bytes.len()).await {
                    Some(permit) => Some(permit),
                    None => return,
                },
                _ => None,
            };
            let eof = matches!(line, Line::Eof);
            if client_tx.send((line, permit)).await.is_err() || eof {
                return;
            }
        }
    });
    let drained = Arc::new(Notify::new());
    let client_gone = Arc::new(AtomicBool::new(false));
    let gone = client_gone.clone();
    let wake = drained.clone();
    let out = Outbox::spawn(output, drained.clone(), async move {
        gone.store(true, Ordering::Release);
        wake.notify_one();
    });
    let (child_tx, mut child_rx) = mpsc::channel::<(u64, ChildEvent)>(READ_AHEAD_LINES);
    let cache = Cache::load(cfg.cache_path.as_ref());
    let (crash_timestamps, quarantined) = load_quarantine_state(
        cfg.cache_path.as_ref(),
        cfg.crash_window,
        cfg.reset_quarantine,
    );
    let mut proxy = Proxy {
        cfg,
        out,
        drained: drained.clone(),
        child_tx,
        child_budget: Arc::new(Semaphore::new(MAX_PENDING_BYTES)),
        running: None,
        next_generation: 1,
        client_init: None,
        client_initialized: false,
        negotiated: None,
        pending_client_init: None,
        cache,
        served_tools: None,
        inflight: HashMap::new(),
        describes: HashMap::new(),
        describe_name_taken: false,
        grace_replied_ids: HashSet::new(),
        tools: ToolIndex::default(),
        server_pending: HashMap::new(),
        last_activity: Instant::now(),
        failures: 0,
        crash_timestamps,
        quarantined,
        retry_at: None,
        poisoned: None,
    };
    // The record may be older than the checks.
    if let Some(mut tools) = proxy.cache.tools.take() {
        proxy.ingest(&mut tools, true);
        proxy.cache.tools = Some(tools);
    }
    tokio::pin!(shutdown);
    let result = loop {
        if client_gone.load(Ordering::Acquire) {
            break Ok(());
        }
        let wake = proxy.next_wake();
        let read_client = proxy.accepts_client_input();
        let read_child = proxy.out.pending() < MAX_PENDING_BYTES;
        tokio::select! {
            line = client_rx.recv(), if read_client => match line {
                Some((Line::Data(bytes), permit)) => {
                    proxy.on_client_line(&bytes).await;
                    drop(permit);
                }
                Some((Line::TooLong(meta), _)) => {
                    if let Err(error) = proxy.on_client_too_long(meta) {
                        break Err(error);
                    }
                }
                Some((Line::Eof, _)) | None => break Ok(()),
            },
            Some((generation, event)) = child_rx.recv(), if read_child => {
                proxy.on_child_event(generation, event).await;
            }
            () = drained.notified() => {}
            () = sleep_until_opt(wake) => proxy.on_timer().await,
            () = &mut shutdown => break Ok(()),
        }
    };
    client_reader.abort();
    if let Some(running) = proxy.running.take() {
        stop_process(running, proxy.cfg.stop_grace).await;
    }
    // Give replies already queued for the client a bounded chance to reach it before the process exits.
    let deadline = Instant::now() + OUTPUT_DRAIN_TIMEOUT;
    while proxy.out.pending() > 0
        && !client_gone.load(Ordering::Acquire)
        && Instant::now() < deadline
    {
        let _ = tokio::time::timeout_at(deadline, drained.notified()).await;
    }
    result
}

impl Proxy {
    /// Starts the reaper, then the server inside the reaper's process group. `client_driven`: the client's own
    /// handshake goes to the server (no replay, no queue).
    pub(super) async fn spawn(&mut self, client_driven: bool) -> Result<(), String> {
        let generation = self.next_generation;
        self.next_generation += 1;
        let (mut reaper, pipe) = match spawn_reaper(&self.cfg).await {
            Ok(reaper) => reaper,
            Err(err) => {
                self.record_failure(None);
                return Err(format!(
                    "GOAT could not start the MCP server's process guard: {}",
                    err.kind()
                ));
            }
        };
        let pgid = reaper.id().map_or(0, |pid| pid as i32);
        let mut cmd = Command::new(&self.cfg.program);
        cmd.args(&self.cfg.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(false)
            .process_group(pgid);
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                drop(pipe);
                // SAFETY: plain signal to the group the reaper leads (it is not reaped yet, so the id is ours).
                unsafe { libc::killpg(pgid, libc::SIGKILL) };
                let _ = reaper.wait().await;
                self.record_failure(None);
                return Err(format!(
                    "GOAT could not start the MCP server: {}",
                    err.kind()
                ));
            }
        };
        let stdin = child.stdin.take().map(|stdin| {
            let tx = self.child_tx.clone();
            Outbox::spawn(stdin, self.drained.clone(), async move {
                let _ = tx.send((generation, ChildEvent::Eof)).await;
            })
        });
        if let Some(stdout) = child.stdout.take() {
            let tx = self.child_tx.clone();
            let child_budget = self.child_budget.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                loop {
                    match read_line(&mut reader, MAX_LINE_BYTES).await {
                        Ok(Line::Data(bytes)) => {
                            let Some(permit) = budget(&child_budget, bytes.len()).await else {
                                return;
                            };
                            if tx
                                .send((generation, ChildEvent::Line(bytes, permit)))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        Ok(Line::TooLong(meta)) => {
                            if tx
                                .send((generation, ChildEvent::TooLong(meta)))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        Ok(Line::Eof) | Err(_) => {
                            let _ = tx.send((generation, ChildEvent::Eof)).await;
                            return;
                        }
                    }
                }
            });
        }
        let now = Instant::now();
        self.running = Some(Running {
            generation,
            child,
            stdin,
            pgid,
            reaper: Some((reaper, pipe)),
            started_at: now,
            phase: if client_driven {
                Phase::Ready
            } else {
                Phase::Starting {
                    queue: VecDeque::new(),
                    queued_bytes: 0,
                }
            },
            handshake_deadline: None,
            package_grace_deadline: None,
            package_grace_sent: false,
            initialized_sent: false,
            pinned: false,
        });
        self.last_activity = now;
        Ok(())
    }
}

/// Returns `true` when `(program, args)` invokes a package runner (`npx`, `uvx`, `pnpx`, `bunx`,
/// or `uv tool`/`uv run`) whose first-run cold start may download packages before responding.
pub fn is_package_runner_launcher(program: &OsStr, args: &[OsString]) -> bool {
    let Some(stem) = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            let lower = name.to_ascii_lowercase();
            lower
                .strip_suffix(".cmd")
                .or_else(|| lower.strip_suffix(".exe"))
                .or_else(|| lower.strip_suffix(".bat"))
                .unwrap_or(&lower)
                .to_owned()
        })
    else {
        return false;
    };
    if matches!(stem.as_str(), "npx" | "uvx" | "pnpx" | "bunx") {
        return true;
    }
    if stem == "uv" {
        return args
            .iter()
            .filter_map(|a| a.to_str())
            .find(|a| !a.starts_with('-'))
            .is_some_and(|sub| matches!(sub, "tool" | "run"));
    }
    false
}

/// Closes the server's stdin, SIGTERMs its group, SIGKILLs the group after `grace`, and reaps the server and the
/// reaper. The reaper leads the group and is reaped last, so the group id cannot be reused while it is signalled.
async fn stop_process(mut running: Running, grace: Duration) {
    drop(running.stdin.take());
    let pgid = running.pgid;
    // SAFETY: plain signals to the server's group, which the unreaped reaper still leads.
    unsafe { libc::killpg(pgid, libc::SIGTERM) };
    let _ = tokio::time::timeout(grace, running.child.wait()).await;
    // SAFETY: as above; also ends the reaper and anything that ignored SIGTERM.
    unsafe { libc::killpg(pgid, libc::SIGKILL) };
    let _ = running.child.wait().await;
    if let Some((mut reaper, pipe)) = running.reaper.take() {
        drop(pipe);
        let _ = reaper.wait().await;
    }
}

/// Starts the reaper as the leader of a new process group and waits until it reports that it ignores the group's
/// SIGTERM and watches its pipe.
async fn spawn_reaper(cfg: &LazyStdioConfig) -> std_io::Result<(Child, OwnedFd)> {
    let mut fds = [0i32; 2];
    // SAFETY: `fds` is a valid two-element array for pipe(2).
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std_io::Error::last_os_error());
    }
    // SAFETY: pipe(2) just returned these two descriptors, owned from here on.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in fds {
        // SAFETY: valid descriptors; FD_CLOEXEC keeps the write end out of every child (the server included).
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let mut cmd = Command::new(&cfg.reaper_program);
    cmd.args(&cfg.reaper_args)
        .arg("--grace-ms")
        .arg(cfg.stop_grace.as_millis().to_string())
        .env_clear()
        .stdin(Stdio::from(read))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(false)
        .process_group(0);
    let mut child = cmd.spawn()?;
    let ready = async {
        let mut byte = [0u8; 1];
        match child.stdout.as_mut() {
            Some(out) => out.read_exact(&mut byte).await.map(|_| byte[0] == b'R'),
            None => Ok(false),
        }
    };
    match tokio::time::timeout(REAPER_READY_TIMEOUT, ready).await {
        Ok(Ok(true)) => Ok((child, write)),
        _ => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(std_io::Error::other("the process guard did not start"))
        }
    }
}

/// `lazy-reaper --grace-ms <ms>`: leads a new process group (the proxy starts the server inside it), writes `R` once
/// it is ready, waits for its stdin to close, then stops the group. Refuses to act unless it leads its own group, so
/// it can only ever stop a group it started.
pub fn run_reaper(grace: Duration) -> i32 {
    // SAFETY: getpgrp/getpid have no preconditions.
    let (group, pid) = unsafe { (libc::getpgrp(), libc::getpid()) };
    if group != pid || pid <= 1 {
        eprintln!("lazy-reaper only runs as the leader of the MCP server group the proxy created.");
        return 2;
    }
    // SAFETY: ignoring these signals keeps the reaper alive through the group SIGTERM; set before it reports ready.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    // SAFETY: one byte to stdout (the proxy's pipe) from a valid buffer.
    if unsafe { libc::write(1, b"R".as_ptr().cast(), 1) } != 1 {
        return 1;
    }
    // SAFETY: closing stdout after the ready byte; nothing else is written.
    unsafe { libc::close(1) };
    let mut buf = [0u8; 64];
    loop {
        // SAFETY: reading into a valid buffer from stdin.
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            continue;
        }
        if n < 0 && std_io::Error::last_os_error().kind() == std_io::ErrorKind::Interrupted {
            continue;
        }
        break;
    }
    // SAFETY: signals to the group this process leads, verified above.
    unsafe { libc::killpg(pid, libc::SIGTERM) };
    std::thread::sleep(grace);
    // SAFETY: as above; this also ends the reaper.
    unsafe { libc::killpg(pid, libc::SIGKILL) };
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_runner_detection_and_eight_second_default_grace() {
        assert_eq!(DEFAULT_PACKAGE_STARTUP_GRACE, Duration::from_secs(8));
        assert!(is_package_runner_launcher(
            OsStr::new("npx"),
            &[OsString::from("-y"), OsString::from("@mcp/srv")]
        ));
        assert!(is_package_runner_launcher(
            OsStr::new("/usr/local/bin/uvx"),
            &[OsString::from("mcp-server-fetch")]
        ));
        assert!(is_package_runner_launcher(
            OsStr::new("uv"),
            &[OsString::from("tool"), OsString::from("run")]
        ));
        assert!(!is_package_runner_launcher(
            OsStr::new("node"),
            &[OsString::from("server.js")]
        ));
    }
}
