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

mod hello;
pub use hello::{
    Features, HcVersionStatus, PROTOCOL_GENERATION, evaluate_hc_version, parse_hello_version,
};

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
    Facts(Vec<u8>),
    SizeControl {
        cols: u16,
        rows: u16,
        leads: bool,
    },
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

/// A stream's receiver and how many events it was sent.
struct OpenStream {
    events: mpsc::UnboundedSender<StreamEvent>,
    delivered: u64,
}

#[derive(Default)]
struct State {
    pending: HashMap<u64, Reply>,
    streams: HashMap<u32, OpenStream>,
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
    fate: Option<frame::WriteFateGuard>,
}

struct Inner {
    out: mpsc::Sender<OutboundFrame>,
    state: Mutex<State>,
    next_id: AtomicU64,
    closed: AtomicBool,
    features: Features,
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
            let mut line =
                serde_json::to_vec(&hello).map_err(|e| HcError::Protocol(e.to_string()))?;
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
            let features = Features::negotiate(&result)?;
            Ok((reader, write, result, features))
        };
        let (mut reader, write, result, features) = tokio::time::timeout(timeout, handshake)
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
            features,
            server_version,
            version_status,
        });
        let writer_handle: Arc<Mutex<Option<AbortHandle>>> = Arc::new(Mutex::new(None));
        let reader_inner = inner.clone();
        let reader_writer_handle = writer_handle.clone();
        let reader = tokio::spawn(async move {
            while let Ok(Some(f)) = frame::read_frame(&mut reader).await {
                dispatch(&reader_inner, f);
            }
            shut(&reader_inner);
            if let Some(writer) = reader_writer_handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                writer.abort();
            }
        });
        let writer = spawn_writer(write, out_rx, Some((inner.clone(), reader.abort_handle())));
        {
            let mut slot = writer_handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if inner.closed.load(Ordering::Acquire) {
                writer.abort();
            } else {
                *slot = Some(writer.abort_handle());
            }
        }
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

    pub fn features(&self) -> &Features {
        &self.inner.features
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
        self.features().require(method)?;
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pending
                .remove(&id);
        };
        let exchange = async {
            let encoded = serde_json::to_vec(&message).map_err(|e| {
                forget();
                HcError::Protocol(e.to_string())
            })?;
            if let Err(e) = self
                .send_frame_confirmed(0, frame::DATA, &encoded, None)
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
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.streams.retain(|_, stream| !stream.events.is_closed());
        state.dropped_streams.remove(&channel);
        let early = state
            .early
            .remove(&channel)
            .map(|entry| entry.events)
            .unwrap_or_default();
        let delivered = early.len() as u64;
        let ended = early.iter().any(|e| matches!(e, StreamEvent::Closed(_)));
        for event in early {
            let _ = tx.send(event);
        }
        if self.is_closed() && !ended {
            let _ = tx.send(StreamEvent::Closed(json!({"reason": "core_disconnected"})));
        } else if !ended {
            state.streams.insert(
                channel,
                OpenStream {
                    events: tx,
                    delivered,
                },
            );
        }
        rx
    }

    /// How many events an open stream's receiver was sent; `None` once the stream closed. A receiver that took in fewer
    /// is behind what this host already has.
    pub fn delivered(&self, channel: u32) -> Option<u64> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .streams
            .get(&channel)
            .map(|stream| stream.delivered)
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
        if kind == frame::AUTOMATIC_INPUT && !self.features().automatic_input {
            return Err(HcError::Protocol(
                "hc does not advertise automatic_input".into(),
            ));
        }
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
                fate: None,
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
        for chunk in super::conpty_dec9001::split_input_preserving_sequences(bytes, 1 << 20) {
            self.send_frame_confirmed(channel, frame::DATA, chunk, allow.clone())
                .await?;
        }
        Ok(())
    }

    /// Sends one single-frame terminal input with a writer-side, Drop-guarded [`frame::WriteFateGuard`].
    /// `on_fate` is guaranteed to run inside the writer (or on drop/abort) even if the caller future
    /// is cancelled mid-flight, distinguishing pre-write refusal/close from post-start `OutcomeUnknown`.
    pub async fn send_input_with_fate(
        &self,
        channel: u32,
        bytes: &[u8],
        allow: Option<FrameGuard>,
        on_fate: impl FnOnce(frame::FrameWriteFate) + Send + 'static,
    ) -> Result<(), HcError> {
        if bytes.len() > super::lease::MAX_LEASED_INPUT_BYTES {
            on_fate(frame::FrameWriteFate::NotWrittenRejected);
            return Err(HcError::Protocol(format!(
                "leased input of {} bytes exceeds single-frame limit",
                bytes.len()
            )));
        }
        let deadline_hit = Arc::new(AtomicBool::new(false));
        let deadline_flag = deadline_hit.clone();
        let guarded = match (
            goat2_engine_api::brain_deadline::call_brain_deadline(),
            allow,
        ) {
            (Some(deadline), Some(own)) => Some(Arc::new(move || {
                if deadline.passed() {
                    deadline_flag.store(true, Ordering::Release);
                    return false;
                }
                own()
            }) as FrameGuard),
            (Some(deadline), None) => Some(Arc::new(move || {
                if deadline.passed() {
                    deadline_flag.store(true, Ordering::Release);
                    return false;
                }
                true
            }) as FrameGuard),
            (None, own) => own,
        };
        let fate_guard = frame::WriteFateGuard::new(move |fate| {
            let resolved = if fate == frame::FrameWriteFate::NotWrittenRejected
                && deadline_hit.load(Ordering::Acquire)
            {
                frame::FrameWriteFate::NotWrittenBrainDeadline
            } else {
                fate
            };
            on_fate(resolved);
        });
        if self.is_closed() {
            fate_guard.resolve(frame::FrameWriteFate::NotWrittenClosed);
            return Err(HcError::Closed);
        }
        if let Some(ref check) = guarded
            && !check()
        {
            if goat2_engine_api::brain_deadline::call_brain_deadline_passed() {
                fate_guard.resolve(frame::FrameWriteFate::NotWrittenBrainDeadline);
                return Err(HcError::BrainDeadline);
            }
            fate_guard.resolve(frame::FrameWriteFate::NotWrittenRejected);
            return Ok(());
        }
        self.inner
            .out
            .send(OutboundFrame {
                bytes: frame::encode(channel, frame::DATA, bytes),
                allow: guarded,
                on_sent: None,
                fate: Some(fate_guard),
            })
            .await
            .map_err(|_| HcError::Closed)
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
        let reply = inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending
            .remove(&id);
        if let Some(reply) = reply {
            let _ = reply.send(rpc_result(&message));
        }
        return;
    }
    let event = match f.kind {
        frame::DATA => StreamEvent::Data(f.payload),
        frame::FACTS => StreamEvent::Facts(f.payload),
        frame::SIZE_CONTROL if inner.features.size_control => {
            let Some((cols, rows, leads)) = frame::parse_size_control(&f.payload) else {
                return;
            };
            StreamEvent::SizeControl { cols, rows, leads }
        }
        // AUTOMATIC_INPUT travels toward hc only. It is never terminal output.
        frame::AUTOMATIC_INPUT => return,
        frame::RESIZE => match frame::parse_resize(&f.payload) {
            Some((cols, rows)) => StreamEvent::Resize { cols, rows },
            None => return,
        },
        frame::CLOSE => StreamEvent::Closed(
            serde_json::from_slice(&f.payload).unwrap_or_else(|_| json!({"reason": "closed"})),
        ),
        _ => return,
    };
    let mut state = inner
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let closing = matches!(event, StreamEvent::Closed(_));
    match state.streams.get_mut(&f.channel) {
        Some(stream) => {
            stream.delivered += 1;
            if stream.events.send(event).is_err() {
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
                StreamEvent::Data(bytes) | StreamEvent::Facts(bytes) => bytes.len(),
                StreamEvent::Resize { .. }
                | StreamEvent::SizeControl { .. }
                | StreamEvent::Closed(_) => 0,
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
    let mut state = inner
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    inner.closed.store(true, Ordering::Release);
    for (_, reply) in state.pending.drain() {
        let _ = reply.send(Err(HcError::Closed));
    }
    for (_, stream) in state.streams.drain() {
        let _ = stream
            .events
            .send(StreamEvent::Closed(json!({"reason": "core_disconnected"})));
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
        while let Some(mut frame) = out_rx.recv().await {
            if let Some(allow) = frame.allow
                && !allow()
            {
                if let Some(fate) = frame.fate.take() {
                    fate.resolve(frame::FrameWriteFate::NotWrittenRejected);
                }
                continue;
            }
            if let Some(ref mut fate) = frame.fate {
                fate.mark_started();
            }
            if write.write_all(&frame.bytes).await.is_err() {
                if let Some(fate) = frame.fate.take() {
                    fate.resolve(frame::FrameWriteFate::OutcomeUnknown);
                }
                if let Some((inner, reader)) = on_write_error {
                    shut(&inner);
                    reader.abort();
                }
                break;
            }
            if let Some(fate) = frame.fate.take() {
                fate.resolve(frame::FrameWriteFate::Written);
            }
            if let Some(on_sent) = frame.on_sent {
                on_sent();
            }
        }
    })
}

#[cfg(test)]
mod writer_guard_tests;
