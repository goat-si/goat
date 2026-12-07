//! The caller side of a Pen 2 service stream: spawn `goat2-pen pipe --node <id> --noise <key> --home <dir>
//! @<service>` and accept only its exact ready line (pen/protocol/CONTRACT.md "Exact dial and the ready line").
//! Ported from v1 `packages/pen-protocol/src/ready.ts` (awaitPenReady) @ 916b5ccc1b2: the same 128-byte cap,
//! 25 s deadline, fail-closed stdout rule, kill-and-wait on every failure and a bounded stderr tail.

use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::home::{NodeError, PenNode};
use super::key::{decode_key32, valid_service_name};

/// The ready line is read up to its LF with this cap (ready.ts:6).
pub const READY_CAP: usize = 128;
/// From spawn to a verified ready line: Pen's 15 s dial and 10 s handshake (ready.ts:7).
pub const READY_DEADLINE: Duration = Duration::from_secs(25);
/// What stays of the child's stderr after the ready line, for error text (ready.ts:9).
pub const STDERR_TAIL: usize = 4096;
/// The path line after the ready line is read up to its LF with this cap: `pen-path v1 relay ` and a URL of at
/// most 512 bytes (CONTRACT "Exact dial and the ready line", v1.9).
pub const PATH_LINE_CAP: usize = 600;

/// The address class of a direct path (CONTRACT "Exact dial and the ready line").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectClass {
    /// RFC 1918, `fc00::/7`, link-local or loopback.
    Lan,
    /// Tailscale's `100.64.0.0/10` or `fd7a:115c:a1e0::/48`.
    Tailscale,
    /// Any other address, or a class a newer Pen names.
    Other,
}

/// The path a pipe's session won, from its path line (CONTRACT "Exact dial and the ready line", Pen 1.9+). A session
/// never changes path: a reconnect is a new pipe with its own line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PenPath {
    Direct(DirectClass),
    /// A relay, with its URL when the pipe could name it.
    Relay(Option<String>),
}

/// What a stream's path line said: `None` until it is read, and for good when the pipe wrote none (Pen older than
/// 1.9) or something else; the sender ends with the pipe's stderr.
pub type PathWatch = tokio::sync::watch::Receiver<Option<PenPath>>;

/// Parses one path line without its LF: `pen-path v1 direct <class>` or `pen-path v1 relay [<url>]`. Another
/// version, another first word, extra words or a URL with a control character are not a path line.
pub fn parse_path_line(line: &[u8]) -> Option<PenPath> {
    let line = std::str::from_utf8(line).ok()?;
    if line.len() > PATH_LINE_CAP || line.chars().any(char::is_control) {
        return None;
    }
    let rest = line.strip_prefix("pen-path v1 ")?;
    let words: Vec<&str> = rest.split(' ').collect();
    match words.as_slice() {
        ["direct", class] => Some(PenPath::Direct(match *class {
            "lan" => DirectClass::Lan,
            "tailscale" => DirectClass::Tailscale,
            "" => return None,
            _ => DirectClass::Other,
        })),
        ["relay"] => Some(PenPath::Relay(None)),
        ["relay", url] if !url.is_empty() && url.len() <= 512 => {
            Some(PenPath::Relay(relay_label(url)))
        }
        _ => None,
    }
}

/// A relay URL as the host keeps and shows it: scheme, host, port and path, never userinfo, a query or a fragment
/// (a relay list may hold a token there). A Pen 1.9 pipe already writes it so; this holds for any other writer.
fn relay_label(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return None;
    }
    let rest = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{host}{path}"))
}

/// Reads the first line after the ready line, as the pipe's stderr arrives, and settles the path once.
struct PathScan {
    buf: Vec<u8>,
    tx: Option<tokio::sync::watch::Sender<Option<PenPath>>>,
}

impl PathScan {
    fn feed(&mut self, bytes: &[u8]) {
        let Some(tx) = self.tx.as_ref() else {
            return;
        };
        let room = (PATH_LINE_CAP + 1).saturating_sub(self.buf.len());
        self.buf.extend_from_slice(&bytes[..bytes.len().min(room)]);
        if let Some(lf) = self.buf.iter().position(|&c| c == b'\n') {
            if let Some(path) = parse_path_line(&self.buf[..lf]) {
                tx.send_replace(Some(path));
            }
            self.done();
        } else if self.buf.len() > PATH_LINE_CAP {
            self.done();
        }
    }

    /// No path line can come any more: watchers see the sender end.
    fn done(&mut self) {
        self.tx = None;
        self.buf = Vec::new();
    }
}

/// The member to dial, as the snapshot watch reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceTarget {
    pub node_id: String,
    pub noise_pub: String,
}

/// Why no stream opened (ready.ts:11 PenReadyFailure). Each one left no child running.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("{0}")]
    Node(#[from] NodeError),
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("the pipe did not start: {0}")]
    Spawn(std::io::Error),
    #[error("the pipe's first stderr line is not the ready line for the requested member")]
    Line,
    #[error("the pipe wrote to stdout before its ready line")]
    Stdout,
    #[error("the pipe ended before its ready line")]
    Exit,
    #[error("no ready line within the deadline")]
    Deadline,
    #[error("the pipe could not be stopped: {0}")]
    Cleanup(std::io::Error),
}

/// An open service stream: read the service's bytes, write the caller's; shutdown half-closes. Dropping it
/// closes stdin and leaves the end to the pipe and the node (CONTRACT "Registration": a holder that kills its
/// child leaves the end to the node).
pub struct ServiceStream {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    tail: Arc<Mutex<Vec<u8>>>,
    drain: Option<tokio::task::JoinHandle<()>>,
    path: PathWatch,
}

impl ServiceStream {
    /// The path this stream's session won, once its path line is read (Pen 1.9+); `None` for good with an older Pen.
    pub fn path(&self) -> PathWatch {
        self.path.clone()
    }

    /// The pipe's stderr after the ready line: at most the last 4 KiB.
    pub fn stderr_tail(&self) -> String {
        String::from_utf8_lossy(&self.tail.lock().expect("tail")).into_owned()
    }

    /// The pipe's exit, once it has ended (exit 0: every forwarded byte answered as the contract says), with
    /// its stderr read to the end.
    pub async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.stdin.take();
        let status = self.child.wait().await?;
        if let Some(drain) = self.drain.take() {
            let _ = drain.await;
        }
        Ok(status)
    }
}

impl AsyncRead for ServiceStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for ServiceStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.stdin.as_mut() {
            Some(s) => Pin::new(s).poll_write(cx, data),
            None => Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into())),
        }
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.stdin.as_mut() {
            Some(s) => Pin::new(s).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }
    /// Closes the child's stdin: the pipe half-closes the stream (CONTRACT "Exact dial").
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if let Some(s) = self.stdin.as_mut() {
            std::task::ready!(Pin::new(s).poll_flush(cx))?;
        }
        self.stdin.take();
        Poll::Ready(Ok(()))
    }
}

/// Opens `service` on `target` through `binary` (this channel's goat2-pen or goat2-dev-pen) for the node in
/// `node`'s folder, checked for its channel first.
pub async fn open_service(
    node: &PenNode,
    binary: &Path,
    target: &ServiceTarget,
    service: &str,
) -> Result<ServiceStream, OpenError> {
    open_with(node, binary, target, service, READY_DEADLINE).await
}

pub(crate) async fn open_with(
    node: &PenNode,
    binary: &Path,
    target: &ServiceTarget,
    service: &str,
    deadline: Duration,
) -> Result<ServiceStream, OpenError> {
    open_with_gate(
        node,
        binary,
        target,
        service,
        deadline,
        std::future::ready(()),
    )
    .await
}

/// As [open_with], with the deadline counted from `armed` instead of from the spawn. The ready line is read from
/// the start either way. Production passes a gate that is already open; a test opens it once its stand-in has
/// proved it runs, so the timeout is always tested against a running child (AGENTS.md, owner 2026-11-30; review
/// of e5dd8e52021, cc-01 P1).
pub(crate) async fn open_with_gate(
    node: &PenNode,
    binary: &Path,
    target: &ServiceTarget,
    service: &str,
    deadline: Duration,
    armed: impl std::future::Future<Output = ()>,
) -> Result<ServiceStream, OpenError> {
    if !valid_service_name(service) {
        return Err(OpenError::Invalid("service name"));
    }
    let id_ok = target.node_id.len() == 26
        && target
            .node_id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c));
    if !id_ok {
        return Err(OpenError::Invalid("node id"));
    }
    if decode_key32(&target.noise_pub).is_none() {
        return Err(OpenError::Invalid("noise key"));
    }
    node.check_channel()?;
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut pipe = Command::new(binary);
    pipe.no_console_window();
    pipe.arg("pipe")
        .arg("--node")
        .arg(&target.node_id)
        .arg("--noise")
        .arg(&target.noise_pub)
        .arg("--home")
        .arg(&node.dir)
        .arg(format!("@{service}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Under the host's spawn lock (goat2_engine_api::spawn_guard): the Pen client's three stdio pipes are
    // made here, so no guarded spawn on another thread inherits them. Only the spawn runs inside it.
    let child =
        goat2_engine_api::spawn_guard::spawn_locked(|| pipe.spawn()).map_err(OpenError::Spawn)?;
    // Until the ready line is accepted the guard owns the child: a caller that gives up (drops this future)
    // kills it, and tokio reaps it (review of 83db2ce5e7f, P1; v1 ready.ts aborted the same way).
    let mut guard = Spawned(Some(child));
    let child = guard.0.as_mut().expect("spawned");
    let (stdin, mut stdout, mut stderr) = (
        child.stdin.take().expect("piped"),
        child.stdout.take().expect("piped"),
        child.stderr.take().expect("piped"),
    );
    let want = format!("pen-ready v1 {} {}\n", target.node_id, target.noise_pub);
    let expiry = async {
        armed.await;
        tokio::time::sleep(deadline).await;
    };
    let ready = tokio::select! {
        // a ready line that is already there wins over an expiry at the same moment, as with timeout() before
        // (review of 5b7d4057037, P2 2)
        biased;
        r = read_ready(child, &mut stdout, &mut stderr, &want) => Ok(r),
        () = expiry => Err(()),
    };
    let rest = match ready {
        Ok(Ok(rest)) => rest,
        Ok(Err(e)) => return Err(kill(guard, e).await),
        Err(_) => return Err(kill(guard, OpenError::Deadline).await),
    };
    let child = guard.0.take().expect("spawned");
    let (path_tx, path) = tokio::sync::watch::channel(None);
    let mut scan = PathScan {
        buf: Vec::new(),
        tx: Some(path_tx),
    };
    scan.feed(&rest);
    let tail = Arc::new(Mutex::new(rest));
    let drain = tail.clone();
    let drain = tokio::spawn(async move {
        let mut chunk = [0u8; 1024];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            scan.feed(&chunk[..n]);
            let mut t = drain.lock().expect("tail");
            t.extend_from_slice(&chunk[..n]);
            let over = t.len().saturating_sub(STDERR_TAIL);
            t.drain(..over);
        }
    });
    Ok(ServiceStream {
        child,
        stdin: Some(stdin),
        stdout,
        tail,
        drain: Some(drain),
        path,
    })
}

/// The child before its ready line: killed when dropped.
struct Spawned(Option<Child>);

impl Drop for Spawned {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.start_kill();
        }
    }
}

/// Kills the child and waits until it has exited before the failure is reported (ready.ts:84-95). When it
/// cannot be signalled and has not exited either, that is the failure reported (review P2 2).
async fn kill(mut guard: Spawned, e: OpenError) -> OpenError {
    let child = guard.0.as_mut().expect("spawned");
    let out = match child.kill().await {
        Ok(()) => e,
        Err(k) => match child.try_wait() {
            Ok(Some(_)) => e,
            _ => OpenError::Cleanup(k),
        },
    };
    if matches!(child.try_wait(), Ok(Some(_))) {
        guard.0 = None; // reaped: nothing left to kill
    }
    out
}

/// Reads stderr up to its first LF (128-byte cap) while watching stdout and the child's exit (which a
/// descendant holding the pipes would hide from EOF, review P2 3); returns the stderr bytes after the
/// accepted line.
async fn read_ready(
    child: &mut Child,
    stdout: &mut ChildStdout,
    stderr: &mut tokio::process::ChildStderr,
    want: &str,
) -> Result<Vec<u8>, OpenError> {
    let mut head = Vec::with_capacity(READY_CAP);
    let mut chunk = [0u8; READY_CAP];
    let mut probe = [0u8; 1];
    // v1 refuses stdout bytes, not a closed stdout (ready.ts:121-124); the exit is watched on its own
    let mut stdout_open = true;
    loop {
        tokio::select! {
            biased;
            n = stdout.read(&mut probe), if stdout_open => {
                match n {
                    Ok(0) => stdout_open = false,
                    Ok(_) => return Err(OpenError::Stdout),
                    Err(_) => return Err(OpenError::Exit),
                }
            }
            n = stderr.read(&mut chunk[..READY_CAP - head.len()]) => {
                let n = n.map_err(|_| OpenError::Exit)?;
                if n == 0 {
                    return Err(OpenError::Exit);
                }
                head.extend_from_slice(&chunk[..n]);
            }
            _ = child.wait() => return Err(OpenError::Exit),
        }
        if let Some(lf) = head.iter().position(|&c| c == b'\n') {
            if &head[..=lf] != want.as_bytes() {
                return Err(OpenError::Line);
            }
            // A stdout byte already waiting was written before the line was accepted (ready.ts:116-120).
            if stdout_waiting(stdout).await {
                return Err(OpenError::Stdout);
            }
            return Ok(head.split_off(lf + 1));
        }
        if head.len() >= READY_CAP {
            return Err(OpenError::Line);
        }
    }
}

/// True when stdout already holds a byte (or fails), without waiting; an ended stdout holds none, as v1
/// counts only readable bytes (ready.ts:116-120; review P2 4).
async fn stdout_waiting(stdout: &mut ChildStdout) -> bool {
    let mut probe = [0u8; 1];
    std::future::poll_fn(|cx| {
        let mut buf = ReadBuf::new(&mut probe);
        match Pin::new(&mut *stdout).poll_read(cx, &mut buf) {
            Poll::Ready(Ok(())) => Poll::Ready(!buf.filled().is_empty()),
            Poll::Ready(Err(_)) => Poll::Ready(true),
            Poll::Pending => Poll::Ready(false),
        }
    })
    .await
}

#[cfg(all(test, unix))]
#[path = "dial_tests.rs"]
mod tests;
