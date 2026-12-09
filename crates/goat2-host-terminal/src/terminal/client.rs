//! One connection to herdr-core in framed mode (herdr-core `schema/README.md` @c0a21b9): JSON-RPC calls on
//! channel 0 run side by side, each attach or event stream gets its own channel. One reader task per
//! connection; writes go through one writer task (bounded queue) so frames never interleave. The socket
//! closes when the last [`HcClient`] clone is dropped.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use super::frame;

/// The protocol generation this client speaks.
pub const PROTOCOL_GENERATION: u64 = 1;

/// Result of comparing a running `herdr-core` (`hc`) daemon's `hello` `version` against
/// [super::HC_PINNED_VERSION].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HcVersionStatus {
    /// Running `hc` matches the pinned version.
    Matched { version: String },
    /// Running `hc` differs from the pinned version; active PTY sessions are preserved and a
    /// clean daemon restart is recommended once active sessions finish.
    Stale { running: String, expected: String },
    /// `hello` omitted or returned an empty `version` string.
    Unknown { expected: String },
}

impl HcVersionStatus {
    pub fn is_stale(&self) -> bool {
        matches!(self, Self::Stale { .. })
    }

    /// The running `hc` is an older release than `expected` (numeric `major.minor.patch`, an
    /// optional `v` prefix and pre-release or build suffix ignored). A newer, equal or unparsable
    /// version is not older.
    pub fn is_older(&self) -> bool {
        match self {
            Self::Stale { running, expected } => {
                matches!((release_triple(running), release_triple(expected)), (Some(r), Some(e)) if r < e)
            }
            Self::Matched { .. } | Self::Unknown { .. } => false,
        }
    }

    /// The running `hc` is this release or an older one (numeric, as [Self::is_older]); a newer
    /// or unparsable version, or none, is not.
    pub fn is_not_newer(&self) -> bool {
        match self {
            Self::Matched { .. } => true,
            Self::Stale { running, expected } => {
                matches!((release_triple(running), release_triple(expected)), (Some(r), Some(e)) if r <= e)
            }
            Self::Unknown { .. } => false,
        }
    }

    pub fn running_version(&self) -> Option<&str> {
        match self {
            Self::Matched { version } => Some(version.as_str()),
            Self::Stale { running, .. } => Some(running.as_str()),
            Self::Unknown { .. } => None,
        }
    }

    pub fn warning_message(&self) -> Option<String> {
        match self {
            Self::Matched { .. } => None,
            Self::Stale { running, expected } => Some(format!(
                "running herdr-core (hc) version {running} differs from pinned {expected}; active terminal sessions are preserved — restart hc once active sessions finish"
            )),
            Self::Unknown { expected } => Some(format!(
                "running herdr-core (hc) did not report a version in hello (expected pinned {expected})"
            )),
        }
    }
}

/// Extracts a trimmed, non-empty `version` string from a `hello` JSON-RPC result object.
pub fn parse_hello_version(hello: &Value) -> Option<String> {
    hello
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn normalize_semver_prefix(version: &str) -> &str {
    match version.strip_prefix('v') {
        Some(rest) if rest.as_bytes().first().is_some_and(u8::is_ascii_digit) => rest,
        _ => version,
    }
}

/// `0.1.22`, `v0.1.22` or `0.1.22-rc.1+abc` as `(0, 1, 22)`; None when it is not three numbers.
fn release_triple(version: &str) -> Option<(u64, u64, u64)> {
    let core = normalize_semver_prefix(version.trim());
    let core = core.split(['-', '+']).next().unwrap_or(core);
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let triple = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(triple)
}

/// Evaluates a `hello` `version` string against `expected` (normally [super::HC_PINNED_VERSION]).
pub fn evaluate_hc_version(running: Option<&str>, expected: &str) -> HcVersionStatus {
    let Some(running) = running.map(str::trim).filter(|v| !v.is_empty()) else {
        return HcVersionStatus::Unknown {
            expected: expected.to_owned(),
        };
    };
    if normalize_semver_prefix(running) == normalize_semver_prefix(expected.trim()) {
        HcVersionStatus::Matched {
            version: running.to_owned(),
        }
    } else {
        HcVersionStatus::Stale {
            running: running.to_owned(),
            expected: expected.to_owned(),
        }
    }
}
/// Frames waiting for the socket; a sender waits when the core stops reading.
const WRITE_QUEUE: usize = 256;
/// Maximum byte length of the newline-delimited JSON-RPC `hello` reply line.
const HELLO_MAX_LINE_BYTES: usize = 64 * 1024;
/// Maximum wall-clock duration allowed for the `hello` handshake.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum number of unattached channels buffered in `State::early`.
const MAX_EARLY_CHANNELS: usize = 64;
/// Maximum number of frames buffered per unattached channel in `State::early`.
const MAX_EARLY_FRAMES_PER_CHANNEL: usize = 256;
/// Maximum total payload bytes buffered per unattached channel in `State::early`.
const MAX_EARLY_BYTES_PER_CHANNEL: usize = 2 * 1024 * 1024;
/// Maximum number of dropped stream channel IDs remembered until `CLOSE` arrives so trailing
/// frames after receiver drop do not re-populate `State::early`.
const MAX_DROPPED_STREAMS: usize = 256;

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum HcError {
    #[error("terminal core unavailable: {0}")]
    Unavailable(String),
    #[error("terminal core permission denied: {0}")]
    PermissionDenied(String),
    #[error("{message}")]
    Rpc {
        kind: String,
        message: String,
        hint: Option<String>,
    },
    #[error("terminal core connection closed")]
    Closed,
    #[error("unexpected reply from terminal core: {0}")]
    Protocol(String),
    /// The Pool's main bot (GOAT2_POOL=1): the brain permit of the MCP call ran out before the
    /// writer reached this frame, so it was not written.
    #[error(
        "not sent: this machine's Pool brain permit ran out before the terminal frame was written"
    )]
    BrainDeadline,
    /// The Pool's main bot (GOAT2_POOL=1): the writer finished this frame (or a step of the same
    /// operation took effect) after the brain deadline of the MCP call: it may have taken effect.
    #[error(
        "the terminal operation may have taken effect after this machine's Pool brain permit ran out"
    )]
    LateWrite,
}

/// The writer guard of a frame sent inside a gated MCP call of the Pool's main bot (GOAT2_POOL=1):
/// written only before the call's brain deadline, and only if the caller's own guard allows it.
fn with_brain_deadline(allow: Option<FrameGuard>) -> Option<FrameGuard> {
    let Some(deadline) = goat2_engine_api::brain_deadline::call_brain_deadline() else {
        return allow;
    };
    Some(match allow {
        None => Arc::new(move || !deadline.passed()),
        Some(own) => Arc::new(move || !deadline.passed() && own()),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    Data(Vec<u8>),
    Resize {
        cols: u16,
        rows: u16,
    },
    /// The stream ended; the core's JSON reason (`{"reason":"exited","exit_code":0,...}`), or
    /// `{"reason":"core_disconnected"}` when the connection dropped.
    Closed(Value),
}

type Reply = oneshot::Sender<Result<Value, HcError>>;

#[derive(Default)]
struct EarlyChannel {
    events: Vec<StreamEvent>,
    bytes: usize,
    overflowed: bool,
}

#[derive(Default)]
struct State {
    pending: HashMap<u64, Reply>,
    streams: HashMap<u32, mpsc::UnboundedSender<StreamEvent>>,
    /// Stream frames that arrived before their channel was opened here (the attach reply precedes
    /// them, but the caller registers after reading the reply).
    early: HashMap<u32, EarlyChannel>,
    /// Channels whose stream receiver dropped before `CLOSE` arrived; trailing frames are
    /// discarded rather than re-buffered in `early`.
    dropped_streams: HashSet<u32>,
}

/// Authorization predicate evaluated by the socket writer right before writing a frame to `hc`.
pub type FrameGuard = Arc<dyn Fn() -> bool + Send + Sync>;

/// Optional callback invoked by the writer only after `allow()` succeeds and `write_all` completes.
pub type FrameCommit = Box<dyn FnOnce() + Send>;

struct OutboundFrame {
    bytes: Vec<u8>,
    allow: Option<FrameGuard>,
    on_sent: Option<FrameCommit>,
}

struct Inner {
    out: mpsc::Sender<OutboundFrame>,
    state: Mutex<State>,
    next_id: AtomicU64,
    closed: AtomicBool,
    server_version: Option<String>,
    version_status: HcVersionStatus,
}

/// Ends the connection's tasks (and so the socket) when the last client clone goes.
struct Tasks {
    reader: AbortHandle,
    writer: AbortHandle,
}

impl Drop for Tasks {
    fn drop(&mut self) {
        self.reader.abort();
        self.writer.abort();
    }
}

#[derive(Clone)]
pub struct HcClient {
    inner: Arc<Inner>,
    _tasks: Arc<Tasks>,
}

/// A client handle that does not keep the connection open.
#[derive(Clone)]
pub struct WeakHcClient {
    inner: std::sync::Weak<Inner>,
    tasks: std::sync::Weak<Tasks>,
}

impl WeakHcClient {
    pub fn upgrade(&self) -> Option<HcClient> {
        Some(HcClient {
            inner: self.inner.upgrade()?,
            _tasks: self.tasks.upgrade()?,
        })
    }
}

impl std::fmt::Debug for HcClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HcClient")
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl HcClient {
    /// Connects, says hello and switches to framed mode. Returns the client and the hello result.
    #[cfg(unix)]
    pub async fn connect(socket: &Path) -> Result<(Self, Value), HcError> {
        Self::connect_with_timeout(socket, HELLO_TIMEOUT).await
    }

    #[cfg(unix)]
    async fn connect_with_timeout(
        socket: &Path,
        timeout: Duration,
    ) -> Result<(Self, Value), HcError> {
        let peer = socket.display().to_string();
        let deadline = tokio::time::Instant::now() + timeout;
        let stream = tokio::time::timeout_at(deadline, tokio::net::UnixStream::connect(socket))
            .await
            .map_err(|_| {
                HcError::Unavailable(format!(
                    "{peer}: connect timed out after {}ms",
                    timeout.as_millis()
                ))
            })?
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    HcError::PermissionDenied(format!("{peer}: {e}"))
                } else {
                    HcError::Unavailable(format!("{peer}: {e}"))
                }
            })?;
        let (read, write) = stream.into_split();
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        Self::connect_stream_with_timeout(read, write, &peer, remaining, timeout).await
    }

    /// Connects to herdr-core's Windows named pipe, says hello, and switches to framed mode.
    #[cfg(windows)]
    pub async fn connect(socket: &Path) -> Result<(Self, Value), HcError> {
        Self::connect_with_timeout(socket, HELLO_TIMEOUT).await
    }

    #[cfg(windows)]
    async fn connect_with_timeout(
        socket: &Path,
        timeout: Duration,
    ) -> Result<(Self, Value), HcError> {
        const ERROR_PIPE_BUSY: i32 = 231;
        // SECURITY_IDENTIFICATION (0x0001_0000); Tokio's ClientOptions::security_qos_flags
        // automatically ORs SECURITY_SQOS_PRESENT (0x0010_0000) so the pipe server cannot
        // impersonate this client (matching herdr-core@v0.1.22).
        const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
        const PIPE_BUSY_MAX_ATTEMPTS: usize = 50;
        const PIPE_BUSY_RETRY_DELAY: Duration = Duration::from_millis(20);
        const PIPE_BUSY_MAX_WAIT: Duration = Duration::from_secs(1);

        let peer = socket.display().to_string();
        let start = tokio::time::Instant::now();
        let deadline = start + timeout;
        let busy_deadline = deadline.min(start + PIPE_BUSY_MAX_WAIT);
        let mut attempt = 0usize;
        let stream = loop {
            let mut opts = tokio::net::windows::named_pipe::ClientOptions::new();
            opts.security_qos_flags(SECURITY_IDENTIFICATION);
            match opts.open(socket) {
                Ok(pipe) => break pipe,
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    attempt += 1;
                    let now = tokio::time::Instant::now();
                    if attempt >= PIPE_BUSY_MAX_ATTEMPTS || now >= busy_deadline {
                        return Err(HcError::Unavailable(format!(
                            "{peer}: named pipe stayed busy after {attempt} attempts"
                        )));
                    }
                    tokio::time::sleep(PIPE_BUSY_RETRY_DELAY.min(busy_deadline - now)).await;
                }
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    return Err(HcError::PermissionDenied(format!(
                        "{peer}: permission denied opening named pipe (check whether herdr-core is running at a different elevation or under another user): {e}"
                    )));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(HcError::Unavailable(format!(
                        "{peer}: named pipe not found (herdr-core is not listening): {e}"
                    )));
                }
                Err(e) => {
                    return Err(HcError::Unavailable(format!("{peer}: {e}")));
                }
            }
        };
        let (read, write) = tokio::io::split(stream);
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        Self::connect_stream_with_timeout(read, write, &peer, remaining, timeout).await
    }

    #[cfg(not(any(unix, windows)))]
    pub async fn connect(_socket: &Path) -> Result<(Self, Value), HcError> {
        Err(HcError::Unavailable(
            "terminals require a Unix domain socket or Windows named pipe transport".into(),
        ))
    }

    /// Performs the framed-mode `hello` handshake on any async byte stream and spawns the
    /// connection's reader and writer tasks.
    pub async fn connect_stream<R, W>(read: R, write: W) -> Result<(Self, Value), HcError>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::connect_stream_with_timeout(read, write, "stream", HELLO_TIMEOUT, HELLO_TIMEOUT).await
    }

    async fn connect_stream_with_timeout<R, W>(
        read: R,
        mut write: W,
        peer: &str,
        timeout: Duration,
        reported_timeout: Duration,
    ) -> Result<(Self, Value), HcError>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let handshake = async {
            let mut reader = BufReader::new(read);
            let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "hello",
                "params": {"framed": true, "generation": PROTOCOL_GENERATION}});
            let mut line = serde_json::to_vec(&hello).expect("json");
            line.push(b'\n');
            write
                .write_all(&line)
                .await
                .map_err(|e| HcError::Unavailable(e.to_string()))?;
            write
                .flush()
                .await
                .map_err(|e| HcError::Unavailable(e.to_string()))?;
            let mut reply_buf = Vec::new();
            let read_bytes = (&mut reader)
                .take((HELLO_MAX_LINE_BYTES + 1) as u64)
                .read_until(b'\n', &mut reply_buf)
                .await
                .map_err(|e| HcError::Unavailable(e.to_string()))?;
            if read_bytes == 0 {
                return Err(HcError::Unavailable(
                    "hello: connection closed before reply".into(),
                ));
            }
            if reply_buf.len() > HELLO_MAX_LINE_BYTES {
                return Err(HcError::Protocol(format!(
                    "hello reply exceeded {HELLO_MAX_LINE_BYTES} byte limit"
                )));
            }
            if !reply_buf.ends_with(b"\n") {
                return Err(HcError::Protocol("hello reply ended before newline".into()));
            }
            let reply: Value = serde_json::from_slice(&reply_buf)
                .map_err(|e| HcError::Protocol(format!("hello: {e}")))?;
            let result = rpc_result(&reply)?;
            if result.get("framed") != Some(&Value::Bool(true))
                || result.get("generation").and_then(Value::as_u64) != Some(PROTOCOL_GENERATION)
            {
                return Err(HcError::Protocol(format!(
                    "hello did not switch to framed mode on generation {PROTOCOL_GENERATION}: {result}"
                )));
            }
            Ok((reader, write, result))
        };
        let (mut reader, write, result) =
            tokio::time::timeout(timeout, handshake)
                .await
                .map_err(|_| {
                    HcError::Unavailable(format!(
                        "{peer}: hello handshake timed out after {}ms",
                        reported_timeout.as_millis()
                    ))
                })??;

        let server_version = parse_hello_version(&result);
        let version_status =
            evaluate_hc_version(server_version.as_deref(), super::HC_PINNED_VERSION);
        if let Some(warning) = version_status.warning_message() {
            tracing::warn!(
                running_version = server_version.as_deref().unwrap_or("unknown"),
                expected_version = super::HC_PINNED_VERSION,
                peer,
                stale = version_status.is_stale(),
                "{warning}"
            );
        }

        let (out, out_rx) = mpsc::channel::<OutboundFrame>(WRITE_QUEUE);
        let inner = Arc::new(Inner {
            out,
            state: Mutex::new(State::default()),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            server_version,
            version_status,
        });
        let reader_inner = inner.clone();
        let reader = tokio::spawn(async move {
            while let Ok(Some(f)) = frame::read_frame(&mut reader).await {
                dispatch(&reader_inner, f);
            }
            shut(&reader_inner);
        });
        let writer = spawn_writer(write, out_rx, Some((inner.clone(), reader.abort_handle())));
        let tasks = Arc::new(Tasks {
            reader: reader.abort_handle(),
            writer: writer.abort_handle(),
        });
        Ok((
            Self {
                inner,
                _tasks: tasks,
            },
            result,
        ))
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// The `version` reported by `herdr-core` during the `hello` handshake, if present.
    pub fn server_version(&self) -> Option<&str> {
        self.inner.server_version.as_deref()
    }

    /// Comparison of the connected `herdr-core` version against [super::HC_PINNED_VERSION].
    pub fn version_status(&self) -> &HcVersionStatus {
        &self.inner.version_status
    }

    pub fn downgrade(&self) -> WeakHcClient {
        WeakHcClient {
            inner: Arc::downgrade(&self.inner),
            tasks: Arc::downgrade(&self._tasks),
        }
    }

    /// How many handles of this connection exist, this one included ([WeakHcClient]s do not
    /// count). One means nobody else is using the connection.
    pub fn handles(&self) -> usize {
        Arc::strong_count(&self._tasks)
    }

    /// Whether both handles are the same connection.
    pub fn same_connection(&self, other: &HcClient) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// One JSON-RPC call on channel 0.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, HcError> {
        self.call_bounded(method, params, None).await
    }

    /// [Self::call] that gives up after `timeout`: the call is forgotten (a late reply is
    /// dropped) and `HcError::Unavailable` is returned.
    pub async fn call_within(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, HcError> {
        self.call_bounded(method, params, Some(timeout)).await
    }

    async fn call_bounded(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, HcError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.inner.state.lock().expect("hc state");
            if self.is_closed() {
                return Err(HcError::Closed);
            }
            state.pending.insert(id, tx);
        }
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let forget = || {
            self.inner
                .state
                .lock()
                .expect("hc state")
                .pending
                .remove(&id);
        };
        let exchange = async {
            if let Err(e) = self
                .send_frame_confirmed(
                    0,
                    frame::DATA,
                    &serde_json::to_vec(&message).expect("json"),
                    None,
                )
                .await
            {
                forget();
                return Err(e);
            }
            rx.await.map_err(|_| HcError::Closed)?
        };
        let Some(timeout) = timeout else {
            return exchange.await;
        };
        match tokio::time::timeout(timeout, exchange).await {
            Ok(result) => result,
            Err(_) => {
                forget();
                Err(HcError::Unavailable(format!(
                    "{method}: no reply from the terminal core in {} ms",
                    timeout.as_millis()
                )))
            }
        }
    }

    /// Takes the events of a stream channel (from an attach reply), including any that arrived early.
    pub fn open_stream(&self, channel: u32) -> mpsc::UnboundedReceiver<StreamEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut state = self.inner.state.lock().expect("hc state");
        state.streams.retain(|_, sender| !sender.is_closed());
        state.dropped_streams.remove(&channel);
        let early = state
            .early
            .remove(&channel)
            .map(|entry| entry.events)
            .unwrap_or_default();
        let ended = early.iter().any(|e| matches!(e, StreamEvent::Closed(_)));
        for event in early {
            let _ = tx.send(event);
        }
        if self.is_closed() && !ended {
            let _ = tx.send(StreamEvent::Closed(json!({"reason": "core_disconnected"})));
        } else if !ended {
            state.streams.insert(channel, tx);
        }
        rx
    }

    pub async fn send_frame(&self, channel: u32, kind: u8, payload: &[u8]) -> Result<(), HcError> {
        self.send_frame_guarded(channel, kind, payload, None).await
    }

    pub async fn send_frame_guarded(
        &self,
        channel: u32,
        kind: u8,
        payload: &[u8],
        allow: Option<FrameGuard>,
    ) -> Result<(), HcError> {
        self.send_frame_guarded_with_commit(channel, kind, payload, allow, None)
            .await
    }

    pub async fn send_frame_guarded_with_commit(
        &self,
        channel: u32,
        kind: u8,
        payload: &[u8],
        allow: Option<FrameGuard>,
        on_sent: Option<FrameCommit>,
    ) -> Result<(), HcError> {
        let allow = with_brain_deadline(allow);
        if self.is_closed() {
            return Err(HcError::Closed);
        }
        if let Some(ref check) = allow
            && !check()
        {
            if goat2_engine_api::brain_deadline::call_brain_deadline_passed() {
                return Err(HcError::BrainDeadline);
            }
            return Ok(());
        }
        self.inner
            .out
            .send(OutboundFrame {
                bytes: frame::encode(channel, kind, payload),
                allow,
                on_sent,
            })
            .await
            .map_err(|_| HcError::Closed)
    }

    /// Inside a gated MCP call (a brain deadline in this task): sends the frame and waits until the
    /// writer has written it, so a frame the writer drops at the deadline is reported, never taken
    /// for sent (and an RPC never waits for the answer to a request that did not leave). Outside
    /// one, as [Self::send_frame_guarded].
    async fn send_frame_confirmed(
        &self,
        channel: u32,
        kind: u8,
        payload: &[u8],
        allow: Option<FrameGuard>,
    ) -> Result<(), HcError> {
        let Some(deadline) = goat2_engine_api::brain_deadline::call_brain_deadline() else {
            return self.send_frame_guarded(channel, kind, payload, allow).await;
        };
        // The commit runs after the frame's own write finished: it says whether that was late (a
        // frame whose write began before the deadline cannot be called back once it started).
        let (sent_tx, sent_rx) = oneshot::channel::<bool>();
        let commit: FrameCommit = Box::new(move || {
            let _ = sent_tx.send(deadline.passed());
        });
        self.send_frame_guarded_with_commit(channel, kind, payload, allow, Some(commit))
            .await?;
        match sent_rx.await {
            Ok(false) => Ok(()),
            Ok(true) => Err(HcError::LateWrite),
            // Dropped unwritten: by the deadline guard, or the connection went away.
            Err(_) if deadline.passed() => Err(HcError::BrainDeadline),
            Err(_) => Err(HcError::Closed),
        }
    }

    /// Keys or pasted text for a stream, split to stay under the frame limit.
    pub async fn send_input(&self, channel: u32, bytes: &[u8]) -> Result<(), HcError> {
        self.send_input_guarded(channel, bytes, None).await
    }

    pub async fn send_input_guarded(
        &self,
        channel: u32,
        bytes: &[u8],
        allow: Option<FrameGuard>,
    ) -> Result<(), HcError> {
        for chunk in bytes.chunks(1 << 20) {
            self.send_frame_confirmed(channel, frame::DATA, chunk, allow.clone())
                .await?;
        }
        Ok(())
    }
}

fn rpc_result(message: &Value) -> Result<Value, HcError> {
    if let Some(error) = message.get("error") {
        let data = error.get("data");
        return Err(HcError::Rpc {
            kind: data
                .and_then(|d| d.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("error")
                .to_string(),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("terminal core error")
                .to_string(),
            hint: data
                .and_then(|d| d.get("hint"))
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }
    message
        .get("result")
        .cloned()
        .ok_or_else(|| HcError::Protocol(format!("no result in {message}")))
}

fn dispatch(inner: &Inner, f: frame::Frame) {
    if f.channel == 0 {
        // Replies resolve their call; notifications (events, heartbeats) are not used by this client.
        let Ok(message) = serde_json::from_slice::<Value>(&f.payload) else {
            return;
        };
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            return;
        };
        let reply = inner.state.lock().expect("hc state").pending.remove(&id);
        if let Some(reply) = reply {
            let _ = reply.send(rpc_result(&message));
        }
        return;
    }
    let event = match f.kind {
        frame::DATA => StreamEvent::Data(f.payload),
        frame::RESIZE => match frame::parse_resize(&f.payload) {
            Some((cols, rows)) => StreamEvent::Resize { cols, rows },
            None => return,
        },
        frame::CLOSE => StreamEvent::Closed(
            serde_json::from_slice(&f.payload).unwrap_or_else(|_| json!({"reason": "closed"})),
        ),
        _ => return,
    };
    let mut state = inner.state.lock().expect("hc state");
    let closing = matches!(event, StreamEvent::Closed(_));
    match state.streams.get(&f.channel) {
        Some(tx) => {
            if tx.send(event).is_err() {
                state.streams.remove(&f.channel);
                if !closing && state.dropped_streams.len() < MAX_DROPPED_STREAMS {
                    state.dropped_streams.insert(f.channel);
                }
            } else if closing {
                state.streams.remove(&f.channel);
            }
        }
        None => {
            if state.dropped_streams.contains(&f.channel) {
                if closing {
                    state.dropped_streams.remove(&f.channel);
                }
                return;
            }
            if !state.early.contains_key(&f.channel) && state.early.len() >= MAX_EARLY_CHANNELS {
                return;
            }
            let event_bytes = match &event {
                StreamEvent::Data(bytes) => bytes.len(),
                StreamEvent::Resize { .. } | StreamEvent::Closed(_) => 0,
            };
            let entry = state.early.entry(f.channel).or_default();
            if entry.overflowed {
                return;
            }
            if closing {
                if entry.events.len() >= MAX_EARLY_FRAMES_PER_CHANNEL {
                    entry.events.pop();
                }
                entry.events.push(event);
                return;
            }
            if entry.events.len() >= MAX_EARLY_FRAMES_PER_CHANNEL
                || entry.bytes.saturating_add(event_bytes) > MAX_EARLY_BYTES_PER_CHANNEL
            {
                entry.events.clear();
                entry.bytes = 0;
                entry.overflowed = true;
                entry.events.push(StreamEvent::Closed(
                    json!({"reason": "early_buffer_overflow"}),
                ));
                return;
            }
            entry.bytes = entry.bytes.saturating_add(event_bytes);
            entry.events.push(event);
        }
    }
}

fn shut(inner: &Inner) {
    let mut state = inner.state.lock().expect("hc state");
    inner.closed.store(true, Ordering::Release);
    for (_, reply) in state.pending.drain() {
        let _ = reply.send(Err(HcError::Closed));
    }
    for (_, tx) in state.streams.drain() {
        let _ = tx.send(StreamEvent::Closed(json!({"reason": "core_disconnected"})));
    }
    state.early.clear();
    state.dropped_streams.clear();
}

fn spawn_writer<W: AsyncWriteExt + Unpin + Send + 'static>(
    mut write: W,
    mut out_rx: mpsc::Receiver<OutboundFrame>,
    on_write_error: Option<(Arc<Inner>, AbortHandle)>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if let Some(allow) = frame.allow
                && !allow()
            {
                continue;
            }
            if write.write_all(&frame.bytes).await.is_err() {
                if let Some((inner, reader)) = on_write_error {
                    shut(&inner);
                    reader.abort();
                }
                break;
            }
            if let Some(on_sent) = frame.on_sent {
                on_sent();
            }
        }
    })
}

#[cfg(test)]
mod writer_guard_tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    /// C4 fresh review R3 P1: a frame whose own write began before the brain deadline and finished
    /// after it (the socket was not writable) cannot be called back: the send reports LateWrite
    /// (it may have taken effect), never success and never "nothing done".
    #[tokio::test]
    async fn a_frame_whose_own_write_outlasts_the_brain_deadline_is_reported_late() {
        use goat2_engine_api::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};
        let (mut reader, writer_half) = tokio::io::duplex(64);
        let client = test_client(writer_half);
        let soon = BrainDeadline {
            until: std::time::Instant::now() + std::time::Duration::from_millis(200),
            until_wall_ms: wall_now_ms() + 60_000,
        };
        let big = vec![b'L'; 256];
        let sending = {
            let client = client.clone();
            tokio::spawn(
                CALL_BRAIN_DEADLINE.scope(soon, async move { client.send_input(1, &big).await }),
            )
        };
        // The writer starts the frame (the pipe takes 64 bytes), then waits past the deadline.
        let mut first = [0u8; 1];
        reader.read_exact(&mut first).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let mut rest = vec![0u8; 256];
        reader.read_exact(&mut rest).await.unwrap();
        assert!(matches!(sending.await.unwrap(), Err(HcError::LateWrite)));
    }

    /// A client whose writer is the real one on \`write\` (no reader: nothing answers).
    fn test_client<W: AsyncWriteExt + Unpin + Send + 'static>(write: W) -> HcClient {
        let (out, out_rx) = mpsc::channel::<OutboundFrame>(16);
        let inner = Arc::new(Inner {
            out,
            state: Mutex::new(State::default()),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            server_version: Some(super::super::HC_PINNED_VERSION.to_owned()),
            version_status: HcVersionStatus::Matched {
                version: super::super::HC_PINNED_VERSION.to_owned(),
            },
        });
        let writer = spawn_writer(write, out_rx, None);
        let reader = tokio::spawn(async {});
        HcClient {
            inner,
            _tasks: Arc::new(Tasks {
                reader: reader.abort_handle(),
                writer: writer.abort_handle(),
            }),
        }
    }

    /// C4 fresh review R2 P1: input sent inside an MCP call of the Pool's main bot is written only
    /// before the call's brain deadline. Queued behind a blocked frame while the deadline passes,
    /// the writer skips it and the send reports BrainDeadline (never taken for sent); past the
    /// deadline it is refused unsent; within it, it is written.
    #[tokio::test]
    async fn input_of_a_gated_call_is_never_written_after_its_brain_deadline() {
        use goat2_engine_api::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};
        let (mut reader, writer_half) = tokio::io::duplex(64);
        let client = test_client(writer_half);
        // An unguarded 256-byte frame fills the 64-byte pipe and parks the writer.
        let blocking = vec![b'A'; 256];
        client.send_frame(1, frame::DATA, &blocking).await.unwrap();
        let mut first = [0u8; 1];
        reader.read_exact(&mut first).await.unwrap();

        let soon = BrainDeadline {
            until: std::time::Instant::now() + std::time::Duration::from_millis(200),
            until_wall_ms: wall_now_ms() + 60_000,
        };
        let queued = {
            let client = client.clone();
            tokio::spawn(CALL_BRAIN_DEADLINE.scope(soon, async move {
                client.send_input(1, b"STALE_INPUT").await
            }))
        };
        // The deadline passes while the input waits behind the blocked frame.
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let mut drained = vec![0u8; 255];
        reader.read_exact(&mut drained).await.unwrap();
        assert!(matches!(queued.await.unwrap(), Err(HcError::BrainDeadline)));

        let passed = BrainDeadline {
            until: std::time::Instant::now() + std::time::Duration::from_secs(60),
            until_wall_ms: wall_now_ms() - 1,
        };
        let refused = CALL_BRAIN_DEADLINE
            .scope(passed, client.send_input(1, b"LATE_INPUT"))
            .await;
        assert!(
            matches!(refused, Err(HcError::BrainDeadline)),
            "{refused:?}"
        );

        let open = BrainDeadline {
            until: std::time::Instant::now() + std::time::Duration::from_secs(60),
            until_wall_ms: wall_now_ms() + 60_000,
        };
        CALL_BRAIN_DEADLINE
            .scope(open, client.send_input(1, b"FRESH_INPUT"))
            .await
            .unwrap();
        drop(client);
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).await.unwrap();
        let text = String::from_utf8_lossy(&rest);
        assert!(text.contains("FRESH_INPUT"), "{text:?}");
        assert!(
            !text.contains("STALE_INPUT") && !text.contains("LATE_INPUT"),
            "{text:?}"
        );
    }

    #[tokio::test]
    async fn writer_skips_already_queued_frames_after_guard_revokes() {
        // Tiny duplex buffer (64 bytes) so the first large frame blocks write_all while
        // subsequent frames sit already queued in `out_rx`.
        let (mut reader, writer_half) = tokio::io::duplex(64);
        let (tx, rx) = mpsc::channel::<OutboundFrame>(16);
        let handle = spawn_writer(writer_half, rx, None);

        let allowed = Arc::new(AtomicBool::new(true));
        let guard: FrameGuard = {
            let allowed = allowed.clone();
            Arc::new(move || allowed.load(Ordering::Acquire))
        };
        let committed_revoked = Arc::new(AtomicBool::new(false));
        let committed_local = Arc::new(AtomicBool::new(false));

        // Frame 1 (256 bytes) fills the 64-byte duplex pipe and parks the writer inside write_all.
        let blocking_payload = vec![b'A'; 256];
        tx.send(OutboundFrame {
            bytes: blocking_payload.clone(),
            allow: Some(guard.clone()),
            on_sent: None,
        })
        .await
        .unwrap();
        // Deterministically wait until the writer has started writing Frame 1 into the pipe
        // (1 byte read leaves 63 bytes buffered and 192 bytes of Frame 1 still blocked in write_all).
        let mut first_byte = [0u8; 1];
        reader.read_exact(&mut first_byte).await.unwrap();
        assert_eq!(first_byte[0], b'A');

        // Frame 2 is accepted into HcClient's outbound queue BEFORE revocation.
        let committed_revoked_clone = committed_revoked.clone();
        tx.send(OutboundFrame {
            bytes: b"REVOKED_SECRET_CMD\n".to_vec(),
            allow: Some(guard.clone()),
            on_sent: Some(Box::new(move || {
                committed_revoked_clone.store(true, Ordering::Release);
            })),
        })
        .await
        .unwrap();
        // Frame 3 (unguarded / local) must still be delivered after revocation.
        let committed_local_clone = committed_local.clone();
        tx.send(OutboundFrame {
            bytes: b"LOCAL_OK\n".to_vec(),
            allow: None,
            on_sent: Some(Box::new(move || {
                committed_local_clone.store(true, Ordering::Release);
            })),
        })
        .await
        .unwrap();

        // Revoke the peer while Frame 2 is sitting in the outbound writer queue!
        allowed.store(false, Ordering::Release);
        drop(tx);

        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).await.unwrap();
        handle.await.unwrap();

        let mut received = Vec::with_capacity(1 + rest.len());
        received.push(first_byte[0]);
        received.extend_from_slice(&rest);
        assert!(received.starts_with(&blocking_payload));
        let tail = String::from_utf8_lossy(&received[blocking_payload.len()..]);
        assert!(
            !tail.contains("REVOKED_SECRET_CMD"),
            "already-queued frame must be dropped by writer after revocation, got: {tail:?}"
        );
        assert_eq!(tail, "LOCAL_OK\n");
        assert!(
            !committed_revoked.load(Ordering::Acquire),
            "on_sent must not fire for a revoked frame"
        );
        assert!(
            committed_local.load(Ordering::Acquire),
            "on_sent must fire for delivered frames"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn connect_rejects_oversize_hello_line() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("oversize-hello.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 256];
            let _ = stream.read(&mut buf).await;
            let mut oversize = vec![b'a'; 128 * 1024];
            oversize.push(b'\n');
            let _ = stream.write_all(&oversize).await;
        });

        let err = HcClient::connect(&sock).await.unwrap_err();
        server.await.unwrap();
        match err {
            HcError::Protocol(msg) => {
                assert!(
                    msg.contains("exceeded") || msg.contains("limit"),
                    "expected oversize protocol error, got: {msg}"
                );
            }
            other => panic!("expected HcError::Protocol for oversize hello, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_bounds_early_buffer_prunes_dead_streams_and_shut_clears_early() {
        let (_reader, writer_half) = tokio::io::duplex(64);
        let client = test_client(writer_half);

        // 1. Flooding an unattached channel in state.early must be capped and mark overflow.
        for i in 0..500u32 {
            dispatch(
                &client.inner,
                frame::Frame {
                    channel: 99,
                    kind: frame::DATA,
                    payload: format!("chunk-{i}").into_bytes(),
                },
            );
        }
        {
            let state = client.inner.state.lock().unwrap();
            let early_len = state.early.get(&99).map_or(0, |c| c.events.len());
            assert!(
                early_len <= 256,
                "state.early must bound per-channel buffered frames, got {early_len}"
            );
        }
        let mut rx99 = client.open_stream(99);
        let mut got_overflow_close = false;
        while let Ok(ev) = rx99.try_recv() {
            if let StreamEvent::Closed(v) = ev
                && v.get("reason").and_then(Value::as_str) == Some("early_buffer_overflow")
            {
                got_overflow_close = true;
            }
        }
        assert!(
            got_overflow_close,
            "overflowed early channel must surface early_buffer_overflow close event"
        );

        // 2. Dropping a stream receiver must prune its dead sender on next dispatch and not leak into early.
        let rx42 = client.open_stream(42);
        drop(rx42);
        dispatch(
            &client.inner,
            frame::Frame {
                channel: 42,
                kind: frame::DATA,
                payload: b"after-drop-1".to_vec(),
            },
        );
        dispatch(
            &client.inner,
            frame::Frame {
                channel: 42,
                kind: frame::DATA,
                payload: b"after-drop-2".to_vec(),
            },
        );
        {
            let state = client.inner.state.lock().unwrap();
            assert!(
                !state.streams.contains_key(&42),
                "dead stream sender must be pruned from state.streams"
            );
            assert!(
                !state.early.contains_key(&42),
                "frames for a dropped stream must not re-populate state.early"
            );
        }

        // 3. shut() must clear state.early.
        dispatch(
            &client.inner,
            frame::Frame {
                channel: 77,
                kind: frame::DATA,
                payload: b"orphan-early".to_vec(),
            },
        );
        shut(&client.inner);
        {
            let state = client.inner.state.lock().unwrap();
            assert!(
                state.early.is_empty(),
                "shut() must clear state.early, remaining: {}",
                state.early.len()
            );
            assert!(
                state.dropped_streams.is_empty(),
                "shut() must clear state.dropped_streams"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn connect_times_out_on_stalled_hello() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("stalled-hello.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let (done_tx, done_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            // Hold the connection open without writing a hello reply until the test completes.
            let _ = done_rx.await;
        });

        let err = HcClient::connect_with_timeout(&sock, Duration::from_millis(100))
            .await
            .unwrap_err();
        let _ = done_tx.send(());
        server.await.unwrap();
        match err {
            HcError::Unavailable(msg) => {
                assert!(
                    msg.contains("timed out"),
                    "expected hello timeout error, got: {msg}"
                );
            }
            other => panic!("expected HcError::Unavailable for stalled hello, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_caps_early_channels_and_bytes_and_open_stream_prunes_dead_senders() {
        let (_reader, writer_half) = tokio::io::duplex(64);
        let client = test_client(writer_half);

        // 1. Byte cap per unattached channel triggers early_buffer_overflow even with few frames.
        for _ in 0..3 {
            dispatch(
                &client.inner,
                frame::Frame {
                    channel: 500,
                    kind: frame::DATA,
                    payload: vec![b'x'; 1024 * 1024],
                },
            );
        }
        let mut rx500 = client.open_stream(500);
        assert!(matches!(
            rx500.try_recv(),
            Ok(StreamEvent::Closed(v))
                if v.get("reason").and_then(Value::as_str) == Some("early_buffer_overflow")
        ));

        // 2. Total unattached channel count is bounded by MAX_EARLY_CHANNELS.
        for ch in 1000..1100u32 {
            dispatch(
                &client.inner,
                frame::Frame {
                    channel: ch,
                    kind: frame::DATA,
                    payload: b"hi".to_vec(),
                },
            );
        }
        {
            let state = client.inner.state.lock().unwrap();
            assert_eq!(state.early.len(), MAX_EARLY_CHANNELS);
        }

        // 3. open_stream prunes previously dropped stream senders even if no frames arrived for them.
        let dead_rx = client.open_stream(10);
        drop(dead_rx);
        let _live_rx = client.open_stream(11);
        {
            let state = client.inner.state.lock().unwrap();
            assert!(!state.streams.contains_key(&10));
            assert!(state.streams.contains_key(&11));
        }
    }

    #[tokio::test]
    async fn connect_stream_handles_hello_rpc_stream_events_and_shutdown_over_duplex() {
        let (client_io, server_io) = tokio::io::duplex(4096);
        let (client_read, client_write) = tokio::io::split(client_io);
        let server = tokio::spawn(async move {
            let (s_read, mut s_write) = tokio::io::split(server_io);
            let mut reader = BufReader::new(s_read);
            let mut hello_line = String::new();
            reader.read_line(&mut hello_line).await.unwrap();
            let hello: Value = serde_json::from_str(&hello_line).unwrap();
            assert_eq!(hello["method"], "hello");
            assert_eq!(hello["params"]["framed"], true);
            assert_eq!(hello["params"]["generation"], PROTOCOL_GENERATION);
            let reply = json!({
                "jsonrpc": "2.0",
                "id": hello["id"],
                "result": {"framed": true, "generation": PROTOCOL_GENERATION}
            });
            s_write
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();

            // Read one JSON-RPC call on channel 0, answer it, emit stream frames on channel 7, then close.
            let req = frame::read_frame(&mut reader).await.unwrap().unwrap();
            assert_eq!(req.channel, 0);
            assert_eq!(req.kind, frame::DATA);
            let msg: Value = serde_json::from_slice(&req.payload).unwrap();
            assert_eq!(msg["method"], "ping");
            let rpc_reply = json!({"jsonrpc": "2.0", "id": msg["id"], "result": {"pong": true}});
            s_write
                .write_all(&frame::encode(
                    0,
                    frame::DATA,
                    &serde_json::to_vec(&rpc_reply).unwrap(),
                ))
                .await
                .unwrap();
            s_write
                .write_all(&frame::encode(7, frame::DATA, b"hello-win-pipe"))
                .await
                .unwrap();
            s_write
                .write_all(&frame::encode(
                    7,
                    frame::RESIZE,
                    &frame::resize_payload(100, 30),
                ))
                .await
                .unwrap();
            s_write
                .write_all(&frame::encode(
                    7,
                    frame::CLOSE,
                    &serde_json::to_vec(&json!({"reason": "exited", "exit_code": 0})).unwrap(),
                ))
                .await
                .unwrap();
        });

        let (client, hello_result) = HcClient::connect_stream(client_read, client_write)
            .await
            .unwrap();
        assert_eq!(hello_result["framed"], true);
        let mut rx = client.open_stream(7);
        let pong = client.call("ping", json!({})).await.unwrap();
        assert_eq!(pong["pong"], true);
        assert_eq!(
            rx.recv().await,
            Some(StreamEvent::Data(b"hello-win-pipe".to_vec()))
        );
        assert_eq!(
            rx.recv().await,
            Some(StreamEvent::Resize {
                cols: 100,
                rows: 30
            })
        );
        assert_eq!(
            rx.recv().await,
            Some(StreamEvent::Closed(
                json!({"reason": "exited", "exit_code": 0})
            ))
        );
        server.await.unwrap();
        // Once the server drops the stream, the reader calls shut() and marks the client closed.
        let mut waited = 0;
        while !client.is_closed() && waited < 50 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            waited += 1;
        }
        assert!(client.is_closed());
        assert_eq!(
            client.call("after_close", json!({})).await.unwrap_err(),
            HcError::Closed
        );
    }

    #[tokio::test]
    async fn connect_stream_rejects_oversize_hello_and_times_out_on_stall() {
        // 1. Oversize hello reply over generic stream.
        let (client_io, mut server_io) = tokio::io::duplex(256 * 1024);
        let (client_read, client_write) = tokio::io::split(client_io);
        let server = tokio::spawn(async move {
            let mut buf = [0u8; 256];
            let _ = server_io.read(&mut buf).await;
            let mut oversize = vec![b'a'; HELLO_MAX_LINE_BYTES + 128];
            oversize.push(b'\n');
            let _ = server_io.write_all(&oversize).await;
        });
        let err = HcClient::connect_stream(client_read, client_write)
            .await
            .unwrap_err();
        server.await.unwrap();
        assert!(
            matches!(err, HcError::Protocol(ref m) if m.contains("exceeded")),
            "expected oversize protocol error, got {err:?}"
        );

        // 2. Stalled hello reply over generic stream times out.
        let (client_io, _server_io) = tokio::io::duplex(1024);
        let (client_read, client_write) = tokio::io::split(client_io);
        let err = HcClient::connect_stream_with_timeout(
            client_read,
            client_write,
            "duplex-test",
            Duration::from_millis(80),
            Duration::from_millis(80),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, HcError::Unavailable(ref m) if m.contains("timed out")),
            "expected timeout unavailable error, got {err:?}"
        );
    }

    #[tokio::test]
    async fn write_error_shuts_down_client_and_fails_pending_rpc_promptly() {
        // Two independent duplex channels simulate a half-dead pipe/socket where the write side
        // fails (BrokenPipe) while the read side remains open and silent.
        let (client_read, mut server_write_kept_open) = tokio::io::duplex(4096);
        let (mut server_read, client_write) = tokio::io::duplex(4096);

        let handshake_server = tokio::spawn(async move {
            let mut reader = BufReader::new(&mut server_read);
            let mut hello_line = String::new();
            reader.read_line(&mut hello_line).await.unwrap();
            let hello: Value = serde_json::from_str(&hello_line).unwrap();
            let reply = json!({
                "jsonrpc": "2.0",
                "id": hello["id"],
                "result": {"framed": true, "generation": PROTOCOL_GENERATION}
            });
            server_write_kept_open
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
            // Drop the read half so subsequent client writes fail immediately with BrokenPipe,
            // while returning the write half so the client's reader task stays open if not aborted.
            drop(server_read);
            server_write_kept_open
        });

        let (client, _) = HcClient::connect_stream(client_read, client_write)
            .await
            .unwrap();
        let _keep_read_open = handshake_server.await.unwrap();

        let err = tokio::time::timeout(Duration::from_secs(2), client.call("ping", json!({})))
            .await
            .expect("pending RPC must not hang after write error")
            .unwrap_err();
        assert_eq!(err, HcError::Closed);
        assert!(client.is_closed());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_permission_denied_socket_maps_to_permission_denied() {
        use std::os::unix::fs::PermissionsExt;
        // Root bypasses mode 0o000 checks.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("restricted.sock");
        let _listener = tokio::net::UnixListener::bind(&sock).unwrap();
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o000)).unwrap();

        let err = HcClient::connect(&sock).await.unwrap_err();
        // Restore permissions so tempdir cleanup succeeds cleanly.
        let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
        assert!(
            matches!(err, HcError::PermissionDenied(_)),
            "expected HcError::PermissionDenied, got {err:?}"
        );
    }

    #[tokio::test]
    async fn hello_handshake_detects_stale_and_matching_hc_versions_without_dropping_connection() {
        // Only an older release is older: numeric order, prefix and suffixes ignored.
        let older =
            |running: &str, expected: &str| evaluate_hc_version(Some(running), expected).is_older();
        assert!(older("0.1.21", "0.1.22"));
        assert!(older("v0.1.9", "0.1.22"), "numeric, not text order");
        assert!(older("0.0.99", "0.1.0"));
        assert!(older("0.1.21-rc.1", "0.1.22"));
        assert!(!older("0.1.22", "0.1.22"));
        assert!(!older("0.1.22-rc.1", "0.1.22"), "same release, not older");
        assert!(!older("0.1.23", "0.1.22"));
        assert!(!older("0.2.0", "0.1.22"));
        assert!(!older("0.1", "0.1.22"), "unparsable is never older");
        assert!(!older("nightly", "0.1.22"));
        assert!(!older("0.1.21.4", "0.1.22"));
        assert!(!evaluate_hc_version(None, "0.1.22").is_older());

        assert_eq!(
            evaluate_hc_version(
                Some(super::super::HC_PINNED_VERSION),
                super::super::HC_PINNED_VERSION
            ),
            HcVersionStatus::Matched {
                version: super::super::HC_PINNED_VERSION.to_owned(),
            }
        );
        assert_eq!(
            evaluate_hc_version(
                Some(&format!("v{}", super::super::HC_PINNED_VERSION)),
                super::super::HC_PINNED_VERSION,
            ),
            HcVersionStatus::Matched {
                version: format!("v{}", super::super::HC_PINNED_VERSION),
            }
        );
        assert_eq!(
            evaluate_hc_version(Some("0.1.21"), super::super::HC_PINNED_VERSION),
            HcVersionStatus::Stale {
                running: "0.1.21".to_owned(),
                expected: super::super::HC_PINNED_VERSION.to_owned(),
            }
        );
        assert_eq!(
            evaluate_hc_version(None, super::super::HC_PINNED_VERSION),
            HcVersionStatus::Unknown {
                expected: super::super::HC_PINNED_VERSION.to_owned(),
            }
        );

        let (client_io, server_io) = tokio::io::duplex(4096);
        let (client_read, client_write) = tokio::io::split(client_io);
        let (mut server_read, mut server_write) = tokio::io::split(server_io);
        let server = tokio::spawn(async move {
            let mut reader = BufReader::new(&mut server_read);
            let mut hello_line = String::new();
            reader.read_line(&mut hello_line).await.unwrap();
            let hello: Value = serde_json::from_str(&hello_line).unwrap();
            let reply = json!({
                "jsonrpc": "2.0",
                "id": hello["id"],
                "result": {
                    "framed": true,
                    "generation": PROTOCOL_GENERATION,
                    "version": "0.1.20"
                }
            });
            server_write
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
            // Keep stream open until client finishes checking version status.
            let _ = frame::read_frame(&mut reader).await;
        });

        let (client, _) = HcClient::connect_stream(client_read, client_write)
            .await
            .expect("stale hc version must warn/report rather than failing handshake");
        assert!(!client.is_closed());
        assert_eq!(client.server_version(), Some("0.1.20"));
        assert!(client.version_status().is_stale());
        assert_eq!(
            client.version_status(),
            &HcVersionStatus::Stale {
                running: "0.1.20".to_owned(),
                expected: super::super::HC_PINNED_VERSION.to_owned(),
            }
        );
        drop(client);
        let _ = server.await;
    }
}
