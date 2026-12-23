//! Opening a Pen 2 service stream to a member without a process per stream (PERF-P1-01).
//!
//! A Pen node from v1.13 opens the stream itself on op `service.dial` of its control socket (pen/protocol/CONTRACT.md
//! "Service dial"): the host connects to `control.sock`, sends one request line naming the member by node id and Noise
//! key, and the node answers one line and then carries the stream on that same connection. The node's bytes arrive raw
//! (its half-close is the stream's EOF); the host sends length-prefixed frames, a zero-length frame being its FIN, so
//! the node can tell a half-close from a dropped stream (a socket that ends without that frame aborts the session, as
//! killing a `goat2-pen pipe` did).
//!
//! Every case where the node did not open a stream falls back to the exact pipe ([open_service]): no socket, a node that
//! does not know the op (older than v1.13), a node whose stream slots are full, a node that hung up before answering,
//! GOAT2_PEN_UDS_DIAL=0 (the kill switch), and `GOAT2_PEN_RELAYS` (the pipe's relay override, which the node does not read). The pipe keeps its checks,
//! so a target the node would refuse as malformed gets the pipe's own error. A dial the node made and that failed, a
//! refusal of the member, an answer for another identity, a malformed answer and the 25 s deadline end the open
//! without a pipe: the pipe would make the same dial again.
//!
//! Windows takes the same path: the node listens on an AF_UNIX control socket there too, reached through goat2-mesh's
//! owner-checked bridge ([goat2_mesh::pen::connect]). Before, every host stream on Windows ran a `goat2-pen pipe`
//! process, two per bound peer for as long as the link lived (/mesh/cards and /mesh/live-heads), which looked like a
//! leak of 20+ pipe children on a ten-machine mesh.
//!
//! `GOAT_PEN_IMPL` (Phase 0 blueprint, "One implementation check"): with `rust` selected the dial goes through
//! [goat2_mesh::pen::connect_with] on every OS, so the request follows the same-connection check, and a Go daemon, an
//! unverified one or a check that timed out ends the open as [PenOpenError::ImplCheck] without a pipe. With the default,
//! the request goes out alone exactly as before; a Rust leftover's `impl_unverified` refusal or marked `t=ready` ends
//! the open as [PenOpenError::ImplRefused], and while the supervisor reports a Rust daemon no pipe is started.

use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use goat2_mesh::pen::{
    OpenError, PathWatch, PenChannel, PenNode, ServiceStream, ServiceTarget, open_service,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[cfg(any(unix, windows))]
pub(crate) use uds::UdsStream;

/// Why no service stream opened.
#[derive(Debug, thiserror::Error)]
pub enum PenOpenError {
    /// The pipe was used and failed (goat2-mesh's own reasons).
    #[error(transparent)]
    Pipe(#[from] OpenError),
    /// The node dialed the member and failed, or refused it (`{"t":"failed"|"refused"}`).
    #[error("the Pen node could not open the stream: {0}")]
    Dial(String),
    /// The node answered for a member other than the one asked for.
    #[error("the Pen node answered for another member")]
    Identity,
    /// The node's answer was not one this host understands.
    #[error("the Pen node's service.dial answer is malformed")]
    Answer,
    /// No answer within the pipe's ready deadline.
    #[error("no service.dial answer within the deadline")]
    Deadline,
    /// `GOAT_PEN_IMPL=rust` and the daemon did not pass the implementation check (Go, unverified, or no answer in time):
    /// it received nothing but the check line, and no pipe is started.
    #[error("{0}")]
    ImplCheck(String),
    /// A host on Go met a Rust daemon: it marked its answer (since Phase 4b the stream was opened and is dropped here,
    /// nothing was sent through it), refused the dial (`impl_unverified`, one from before Phase 4b), or the supervisor
    /// reports one for this node (the pipe is paused).
    #[error("the Pen 2 node is goat2-pen-rust, which this host does not drive")]
    ImplRefused,
}

/// True when the default-path host must start no pipe for `node`: its supervisor reports a Rust daemon there.
fn pipe_paused(node: &PenNode) -> bool {
    goat2_mesh::pen::impl_selection().requested == goat2_mesh::pen::PenImpl::Go
        && goat2_mesh::pen::rust_daemon_reported(&node.dir)
}

/// An open service stream: through the node's control socket, or through a pipe.
pub enum PenServiceStream {
    #[cfg(any(unix, windows))]
    Uds(UdsStream),
    Pipe(Box<ServiceStream>),
}

impl PenServiceStream {
    /// The path the stream's session won (see goat2-mesh [ServiceStream::path]).
    pub fn path(&self) -> PathWatch {
        match self {
            #[cfg(any(unix, windows))]
            PenServiceStream::Uds(s) => s.path(),
            PenServiceStream::Pipe(s) => s.path(),
        }
    }

    /// True when the stream runs through a `goat2-pen pipe` process.
    pub fn is_pipe(&self) -> bool {
        matches!(self, PenServiceStream::Pipe(_))
    }
}

impl AsyncRead for PenServiceStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(any(unix, windows))]
            PenServiceStream::Uds(s) => Pin::new(s).poll_read(cx, buf),
            PenServiceStream::Pipe(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for PenServiceStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            #[cfg(any(unix, windows))]
            PenServiceStream::Uds(s) => Pin::new(s).poll_write(cx, data),
            PenServiceStream::Pipe(s) => Pin::new(s).poll_write(cx, data),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(any(unix, windows))]
            PenServiceStream::Uds(s) => Pin::new(s).poll_flush(cx),
            PenServiceStream::Pipe(s) => Pin::new(s).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(any(unix, windows))]
            PenServiceStream::Uds(s) => Pin::new(s).poll_shutdown(cx),
            PenServiceStream::Pipe(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// The variable that replaces the relay list for the pipe (pen/internal/cli/trace.go envRelays, state.Env("RELAYS")).
pub fn relays_env(channel: PenChannel) -> &'static str {
    match channel {
        PenChannel::Release => "GOAT2_PEN_RELAYS",
        PenChannel::Dev => "GOAT2_DEV_PEN_RELAYS",
    }
}

/// The kill switch: GOAT2_PEN_UDS_DIAL=0 makes every stream use the pipe, as before service.dial (a rollback without a
/// new build).
pub const UDS_DIAL_ENV: &str = "GOAT2_PEN_UDS_DIAL";

/// True when the kill switch is set to 0.
pub fn uds_dial_off(var: impl Fn(&str) -> Option<String>) -> bool {
    var(UDS_DIAL_ENV).is_some_and(|v| v.trim() == "0")
}

/// True when the pipe would dial with relays from the environment instead of the node's: only the pipe reads them, so
/// the stream must go through it to keep that path.
pub fn relays_pinned(channel: PenChannel, var: impl Fn(&str) -> Option<String>) -> bool {
    var(relays_env(channel)).is_some_and(|v| !v.trim().is_empty())
}

/// Opens `service` on `target`: through the node's control socket when it can (no process), else through `binary`'s
/// pipe exactly as before.
pub async fn open_pen_service(
    node: &PenNode,
    binary: &Path,
    target: &ServiceTarget,
    service: &str,
) -> Result<PenServiceStream, PenOpenError> {
    #[cfg(any(unix, windows))]
    {
        let var = |k: &str| std::env::var(k).ok();
        if !uds_dial_off(var) && !relays_pinned(node.channel, var) {
            match uds::try_open(node, target, service, uds::Limits::default()).await {
                uds::Outcome::Open(s) => return Ok(PenServiceStream::Uds(s)),
                uds::Outcome::Failed(e) => return Err(e),
                uds::Outcome::Fallback => {}
            }
        }
    }
    if pipe_paused(node) {
        return Err(PenOpenError::ImplRefused);
    }
    Ok(PenServiceStream::Pipe(Box::new(
        open_service(node, binary, target, service).await?,
    )))
}

/// Opens `service` on `target` over the member's direct candidates only (op `service.dial.direct`, Pen v1.20): the
/// node races no relay, and answers at once with nothing dialed when the member publishes no direct address. A link
/// held through a relay asks it to learn whether it can move to a direct path (PERF-P1-08).
///
/// `Ok(None)` when no direct upgrade is possible from here and nothing was dialed: no control socket, the kill switch,
/// a node older than v1.20 (unknown op), or full stream slots. There is never a pipe fallback: the exact pipe races
/// relays too. `Err` when the node dialed and failed (`no_direct_path` included) or answered wrongly.
pub async fn open_pen_service_direct(
    node: &PenNode,
    target: &ServiceTarget,
    service: &str,
) -> Result<Option<PenServiceStream>, PenOpenError> {
    #[cfg(any(unix, windows))]
    {
        let var = |k: &str| std::env::var(k).ok();
        if uds_dial_off(var) {
            return Ok(None);
        }
        match uds::try_open_op(
            node,
            target,
            service,
            uds::Limits::default(),
            uds::DialOp::Direct,
        )
        .await
        {
            uds::Outcome::Open(s) => Ok(Some(PenServiceStream::Uds(s))),
            uds::Outcome::Failed(e) => Err(e),
            uds::Outcome::Fallback => Ok(None),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (node, target, service);
        Ok(None)
    }
}

/// Opens `service` on `target` over the dialing node's primary relay only (op `service.dial.primary`), for a link
/// that runs on `current_relay`: Ok(None) when that relay already is the primary (`no_better_path`, nothing
/// dialed), when the node is older and does not know the op, or when the control socket is off; never a pipe and
/// never another path.
pub async fn open_pen_service_primary(
    node: &PenNode,
    target: &ServiceTarget,
    service: &str,
    current_relay: &str,
) -> Result<Option<PenServiceStream>, PenOpenError> {
    #[cfg(any(unix, windows))]
    {
        if uds_dial_off(|k| std::env::var(k).ok()) {
            return Ok(None);
        }
        match uds::try_open_op(
            node,
            target,
            service,
            uds::Limits::default(),
            uds::DialOp::Primary(current_relay),
        )
        .await
        {
            uds::Outcome::Open(s) => Ok(Some(PenServiceStream::Uds(s))),
            uds::Outcome::Failed(e) => Err(e),
            uds::Outcome::Fallback => Ok(None),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (node, target, service, current_relay);
        Ok(None)
    }
}

#[cfg(any(unix, windows))]
pub(crate) mod uds {
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use std::time::Duration;

    use goat2_mesh::pen::{
        ControlError, PathWatch, PenImpl, PenNode, READY_DEADLINE, ServiceTarget, decode_key32,
        impl_selection, marked_rust, parse_path_line, refused_unverified, valid_service_name,
    };
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader, ReadBuf};
    use tokio::sync::{Notify, oneshot};

    use super::PenOpenError;

    /// The node's control connection: a Unix socket, or on Windows goat2-mesh's bridge to the node's AF_UNIX socket
    /// (tokio has no AF_UNIX stream there).
    #[cfg(unix)]
    type Sock = tokio::net::UnixStream;
    #[cfg(windows)]
    type Sock = goat2_mesh::pen::ControlStream;
    #[cfg(unix)]
    type ReadPart = tokio::net::unix::OwnedReadHalf;
    #[cfg(windows)]
    type ReadPart = tokio::io::ReadHalf<Sock>;
    #[cfg(unix)]
    type WritePart = tokio::net::unix::OwnedWriteHalf;
    #[cfg(windows)]
    type WritePart = tokio::io::WriteHalf<Sock>;

    #[cfg(unix)]
    async fn connect(node: &PenNode) -> std::io::Result<Sock> {
        tokio::net::UnixStream::connect(node.socket_path()).await
    }

    /// Connects only to a socket file that admits this user alone (goat2-mesh refuses any other as PermissionDenied).
    #[cfg(windows)]
    async fn connect(node: &PenNode) -> std::io::Result<Sock> {
        goat2_mesh::pen::connect_with(node, PenImpl::Go)
            .await
            .map(|(sock, _)| sock)
            .map_err(std::io::Error::other)
    }

    /// The Rust-selected connection: the socket after the same-connection check passed (both OSes).
    async fn connect_checked(node: &PenNode) -> Result<Sock, ControlError> {
        goat2_mesh::pen::connect_with(node, PenImpl::Rust)
            .await
            .map(|(sock, _)| sock)
    }

    #[cfg(unix)]
    fn split(sock: Sock) -> (ReadPart, WritePart) {
        sock.into_split()
    }

    #[cfg(windows)]
    fn split(sock: Sock) -> (ReadPart, WritePart) {
        tokio::io::split(sock)
    }

    /// The answer line is read up to its LF with this cap.
    pub(crate) const ANSWER_CAP: usize = 4096;
    /// One frame carries at most this many stream bytes (the node takes up to 1 MiB).
    pub(crate) const MAX_FRAME: usize = 64 << 10;

    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Limits {
        /// Connecting and sending the request; past it the pipe is used.
        pub(crate) connect: Duration,
        /// From the start to the answer (the pipe's ready deadline).
        pub(crate) answer: Duration,
    }

    impl Default for Limits {
        fn default() -> Self {
            Limits {
                connect: Duration::from_secs(2),
                answer: READY_DEADLINE,
            }
        }
    }

    pub(crate) enum Outcome {
        Open(UdsStream),
        Failed(PenOpenError),
        Fallback,
    }

    /// Which service dial op to send.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum DialOp<'a> {
        /// `service.dial`: direct candidates and relays raced (v1.13).
        Any,
        /// `service.dial.direct`: direct candidates only (v1.20).
        Direct,
        /// `service.dial.primary`: the node's primary relay only, for a session that runs on the given relay.
        Primary(&'a str),
    }

    impl DialOp<'_> {
        fn name(self) -> &'static str {
            match self {
                DialOp::Any => "service.dial",
                DialOp::Direct => "service.dial.direct",
                DialOp::Primary(_) => "service.dial.primary",
            }
        }
    }

    fn target_ok(target: &ServiceTarget, service: &str) -> bool {
        valid_service_name(service)
            && target.node_id.len() == 26
            && target
                .node_id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
            && decode_key32(&target.noise_pub).is_some()
    }

    pub(crate) async fn try_open(
        node: &PenNode,
        target: &ServiceTarget,
        service: &str,
        limits: Limits,
    ) -> Outcome {
        try_open_op(node, target, service, limits, DialOp::Any).await
    }

    pub(crate) async fn try_open_op(
        node: &PenNode,
        target: &ServiceTarget,
        service: &str,
        limits: Limits,
        op: DialOp<'_>,
    ) -> Outcome {
        try_open_as(
            node,
            target,
            service,
            limits,
            op,
            impl_selection().requested,
        )
        .await
    }

    /// [try_open_op] for an explicit implementation.
    pub(crate) async fn try_open_as(
        node: &PenNode,
        target: &ServiceTarget,
        service: &str,
        limits: Limits,
        op: DialOp<'_>,
        implementation: PenImpl,
    ) -> Outcome {
        let started = tokio::time::Instant::now();
        // The pipe's own checks answer a malformed target, and a folder of the other channel or none (CONTRACT "State
        // folder": the channel is checked before connecting to control.sock).
        if !target_ok(target, service) || node.check_channel().is_err() {
            return Outcome::Fallback;
        }
        let mut line = serde_json::json!({
            "op": op.name(),
            "nodeId": target.node_id,
            "noisePub": target.noise_pub,
            "name": service,
        });
        if let DialOp::Primary(relay) = op {
            line["relay"] = relay.into();
        }
        let mut line = line.to_string().into_bytes();
        line.push(b'\n');
        let sock = match implementation {
            PenImpl::Go => {
                let connected = tokio::time::timeout(limits.connect, async {
                    let mut s = connect(node).await?;
                    s.write_all(&line).await?;
                    Ok::<_, std::io::Error>(s)
                })
                .await;
                // No node, a node that takes no connection now, or a request that did not go out whole: the node
                // opened nothing.
                let Ok(Ok(sock)) = connected else {
                    return Outcome::Fallback;
                };
                sock
            }
            PenImpl::Rust => {
                let checked = tokio::time::timeout(limits.connect, connect_checked(node)).await;
                let mut sock = match checked {
                    Ok(Ok(sock)) => sock,
                    // no node at all: the (Rust) pipe, which runs the same check itself
                    Ok(Err(ControlError::NoNode(_))) => return Outcome::Fallback,
                    // a Go daemon, an unverified one, or a check that did not end in time: never a fallback
                    Ok(Err(e)) => return Outcome::Failed(PenOpenError::ImplCheck(e.to_string())),
                    Err(_) => {
                        return Outcome::Failed(PenOpenError::ImplCheck(
                            ControlError::ImplUnverified.to_string(),
                        ));
                    }
                };
                // the request goes out on the connection that passed; one that cannot take it opened nothing
                if sock.write_all(&line).await.is_err() {
                    return Outcome::Fallback;
                }
                sock
            }
        };
        let mut io = BufReader::new(sock);
        let left = limits.answer.saturating_sub(started.elapsed());
        let answer = match tokio::time::timeout(left, read_answer(&mut io)).await {
            Err(_) => return Outcome::Failed(PenOpenError::Deadline),
            Ok(Err(AnswerError::Ended)) => return Outcome::Fallback,
            Ok(Err(AnswerError::Malformed)) => return Outcome::Failed(PenOpenError::Answer),
            Ok(Ok(a)) => a,
        };
        decide(answer, target, io, op, implementation)
    }

    enum AnswerError {
        /// The node hung up (or the socket failed) before any byte of an answer: it stopped, or took no stream.
        Ended,
        /// Longer than the cap, or cut off after its first byte.
        Malformed,
    }

    /// A socket that ends with part of an answer read is a broken answer, never a fallback.
    fn ended(line: &[u8]) -> AnswerError {
        if line.is_empty() {
            AnswerError::Ended
        } else {
            AnswerError::Malformed
        }
    }

    /// Reads the answer line without reading past its LF: what follows is the stream.
    async fn read_answer(io: &mut BufReader<Sock>) -> Result<Vec<u8>, AnswerError> {
        let mut line = Vec::new();
        loop {
            let buf = std::future::poll_fn(|cx| {
                Pin::new(&mut *io)
                    .poll_fill_buf(cx)
                    .map(|r| r.map(<[u8]>::to_vec))
            })
            .await
            .map_err(|_| ended(&line))?;
            if buf.is_empty() {
                return Err(ended(&line));
            }
            let (take, done) = match buf.iter().position(|&c| c == b'\n') {
                Some(lf) => (lf + 1, true),
                None => (buf.len(), false),
            };
            line.extend_from_slice(&buf[..take]);
            Pin::new(&mut *io).consume(take);
            if line.len() > ANSWER_CAP {
                return Err(AnswerError::Malformed);
            }
            if done {
                line.pop();
                return Ok(line);
            }
        }
    }

    fn decide(
        answer: Vec<u8>,
        target: &ServiceTarget,
        io: BufReader<Sock>,
        op: DialOp<'_>,
        implementation: PenImpl,
    ) -> Outcome {
        let Ok(value @ serde_json::Value::Object(_)) =
            serde_json::from_slice::<serde_json::Value>(&answer)
        else {
            return Outcome::Failed(PenOpenError::Answer);
        };
        // A Rust daemon refuses a dial from a client that did not pass its check before it dials anything; a default
        // host never takes a stream from one that marked its answer either. Neither falls back to a pipe.
        if refused_unverified(&value) || (implementation == PenImpl::Go && marked_rust(&value)) {
            return Outcome::Failed(PenOpenError::ImplRefused);
        }
        let serde_json::Value::Object(a) = value else {
            return Outcome::Failed(PenOpenError::Answer);
        };
        let text = |k: &str| a.get(k).and_then(|v| v.as_str());
        match text("t") {
            Some("ready") => {
                if text("nodeId") != Some(target.node_id.as_str())
                    || text("noisePub") != Some(target.noise_pub.as_str())
                {
                    return Outcome::Failed(PenOpenError::Identity);
                }
                let path = text("path").and_then(|p| parse_path_line(p.as_bytes()));
                let (_, path) = tokio::sync::watch::channel(path);
                Outcome::Open(UdsStream::new(io, path))
            }
            Some("failed")
                if matches!(op, DialOp::Primary(_)) && text("code") == Some("no_better_path") =>
            {
                Outcome::Fallback
            }
            Some("failed") | Some("refused") => Outcome::Failed(PenOpenError::Dial(
                text("error").unwrap_or_default().to_owned(),
            )),
            // Its stream slots are full: nothing was opened.
            Some("busy") => Outcome::Fallback,
            // A plain error comes before any dial: an older node's unknown op, or a request it refused.
            None if text("error").is_some() => {
                // An older node that lacks only the direct op still has service.dial: nothing to say about it.
                if op == DialOp::Any && text("error").is_some_and(|e| e.contains("unknown op")) {
                    note_no_service_dial();
                }
                Outcome::Fallback
            }
            _ => Outcome::Failed(PenOpenError::Answer),
        }
    }

    /// Says once per host run that the node predates service.dial, so each stream costs a process, instead of paying
    /// it silently (the supervisor restarts such a node onto the bundled goat2-pen and reports it to diagnostics).
    fn note_no_service_dial() {
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(
                "the Pen node has no service.dial (it predates it): every service stream runs a goat2-pen pipe process until the node runs the bundled goat2-pen"
            );
        }
    }

    /// Bytes a stream may hold queued for its writer task (frames included). A write past it waits for the socket.
    pub(crate) const MAX_QUEUED: usize = 256 << 10;

    /// What a stream and its writer task share.
    #[derive(Default)]
    struct Queue {
        /// Whole frames not yet taken by the writer task.
        bytes: Vec<u8>,
        /// Bytes the writer task took and has not finished writing.
        inflight: usize,
        /// The FIN frame was queued: nothing more may be written.
        fin: bool,
        /// The socket failed: every later write, flush and shutdown fails with this kind.
        failed: Option<std::io::ErrorKind>,
        /// The stream's task waiting for room, or for the queue to empty (writes are &mut self: one at a time).
        waiter: Option<std::task::Waker>,
    }

    struct Shared {
        queue: Mutex<Queue>,
        work: Notify,
    }

    impl Shared {
        fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
            self.queue.lock().unwrap_or_else(|p| p.into_inner())
        }
    }

    /// A stream the node carries on its control connection. A write either queues whole frames (a 4-byte length and
    /// the bytes) and reports exactly those bytes, or takes nothing and waits: a cancelled or short write never leaves
    /// half a frame, and a shutdown can always follow. The stream's own writer task drains the queue to the socket, so
    /// nothing waits for a flush. Dropping the stream ends that task at once; the socket closes without the FIN frame,
    /// which the node takes for a dropped stream.
    pub struct UdsStream {
        prefix: Vec<u8>,
        read: ReadPart,
        shared: Arc<Shared>,
        _gone: oneshot::Sender<()>,
        path: PathWatch,
    }

    impl UdsStream {
        fn new(io: BufReader<Sock>, path: PathWatch) -> UdsStream {
            // Bytes the answer read buffered past its line are the stream's first bytes.
            let prefix = io.buffer().to_vec();
            let (read, write) = split(io.into_inner());
            let shared = Arc::new(Shared {
                queue: Mutex::new(Queue::default()),
                work: Notify::new(),
            });
            let (gone_tx, gone) = oneshot::channel();
            tokio::spawn(drain(write, shared.clone(), gone));
            UdsStream {
                prefix,
                read,
                shared,
                _gone: gone_tx,
                path,
            }
        }

        /// A stream on a socket that already carried its answer (tests).
        #[cfg(all(test, unix))]
        pub(crate) fn from_socket(sock: Sock) -> UdsStream {
            let (_, path) = tokio::sync::watch::channel(None);
            UdsStream::new(BufReader::new(sock), path)
        }

        pub(crate) fn path(&self) -> PathWatch {
            self.path.clone()
        }

        /// Ready once everything queued is on the socket.
        fn poll_empty(&self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            let mut q = self.shared.lock();
            if let Some(kind) = q.failed {
                return Poll::Ready(Err(kind.into()));
            }
            if q.bytes.is_empty() && q.inflight == 0 {
                return Poll::Ready(Ok(()));
            }
            q.waiter = Some(cx.waker().clone());
            Poll::Pending
        }
    }

    /// The writer task: takes whatever is queued and writes it, until the stream is dropped or the socket fails.
    async fn drain(mut write: WritePart, shared: Arc<Shared>, mut gone: oneshot::Receiver<()>) {
        loop {
            let chunk = {
                let mut q = shared.lock();
                let chunk = std::mem::take(&mut q.bytes);
                q.inflight = chunk.len();
                chunk
            };
            if chunk.is_empty() {
                tokio::select! {
                    () = shared.work.notified() => continue,
                    _ = &mut gone => return,
                }
            }
            let result = tokio::select! {
                r = write.write_all(&chunk) => r,
                _ = &mut gone => return,
            };
            let mut q = shared.lock();
            q.inflight = 0;
            if let Err(e) = &result {
                q.failed = Some(e.kind());
            }
            if let Some(w) = q.waiter.take() {
                w.wake();
            }
            if result.is_err() {
                return;
            }
        }
    }

    impl AsyncRead for UdsStream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if !self.prefix.is_empty() {
                let n = self.prefix.len().min(buf.remaining());
                buf.put_slice(&self.prefix[..n]);
                self.prefix.drain(..n);
                return Poll::Ready(Ok(()));
            }
            Pin::new(&mut self.read).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for UdsStream {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            data: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            let mut q = self.shared.lock();
            if let Some(kind) = q.failed {
                return Poll::Ready(Err(kind.into()));
            }
            if q.fin {
                return Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()));
            }
            if data.is_empty() {
                return Poll::Ready(Ok(0));
            }
            let room = MAX_QUEUED.saturating_sub(q.bytes.len() + q.inflight);
            if room <= 4 {
                q.waiter = Some(cx.waker().clone());
                return Poll::Pending;
            }
            let n = data.len().min(MAX_FRAME).min(room - 4);
            q.bytes.extend_from_slice(&(n as u32).to_be_bytes());
            q.bytes.extend_from_slice(&data[..n]);
            drop(q);
            self.shared.work.notify_one();
            Poll::Ready(Ok(n))
        }

        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            self.poll_empty(cx)
        }

        /// Queues the FIN frame and waits until it is on the socket: the member gets this side's end, and the node still
        /// delivers what the member sends. The socket itself stays open (its end means the stream was dropped).
        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            {
                let mut q = self.shared.lock();
                if !q.fin && q.failed.is_none() {
                    q.fin = true;
                    q.bytes.extend_from_slice(&0u32.to_be_bytes());
                    drop(q);
                    self.shared.work.notify_one();
                }
            }
            self.poll_empty(cx)
        }
    }
}

#[cfg(all(test, unix))]
#[path = "pen_dial_impl_tests.rs"]
mod impl_tests;
#[cfg(all(test, unix))]
#[path = "pen_dial_tests.rs"]
mod tests;

#[cfg(all(test, any(unix, windows)))]
#[path = "pen_dial_e2e_tests.rs"]
mod e2e_tests;

#[cfg(all(test, windows))]
#[path = "pen_dial_windows_tests.rs"]
mod windows_tests;
