//! One connection to herdr-core in framed mode (herdr-core `schema/README.md` @c0a21b9): JSON-RPC calls on
//! channel 0 run side by side, each attach or event stream gets its own channel. One reader task per
//! connection; writes go through one writer task (bounded queue) so frames never interleave. The socket
//! closes when the last [`HcClient`] clone is dropped.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use super::frame;

/// The protocol generation this client speaks.
pub const PROTOCOL_GENERATION: u64 = 1;
/// Frames waiting for the socket; a sender waits when the core stops reading.
const WRITE_QUEUE: usize = 256;

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum HcError {
    #[error("terminal core unavailable: {0}")]
    Unavailable(String),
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
struct State {
    pending: HashMap<u64, Reply>,
    streams: HashMap<u32, mpsc::UnboundedSender<StreamEvent>>,
    /// Stream frames that arrived before their channel was opened here (the attach reply precedes
    /// them, but the caller registers after reading the reply).
    early: HashMap<u32, Vec<StreamEvent>>,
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
        let stream = tokio::net::UnixStream::connect(socket)
            .await
            .map_err(|e| HcError::Unavailable(format!("{}: {e}", socket.display())))?;
        let (read, mut write) = stream.into_split();
        let mut reader = BufReader::new(read);
        let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "hello",
            "params": {"framed": true, "generation": PROTOCOL_GENERATION}});
        let mut line = serde_json::to_vec(&hello).expect("json");
        line.push(b'\n');
        write
            .write_all(&line)
            .await
            .map_err(|e| HcError::Unavailable(e.to_string()))?;
        let mut reply = String::new();
        reader
            .read_line(&mut reply)
            .await
            .map_err(|e| HcError::Unavailable(e.to_string()))?;
        let reply: Value =
            serde_json::from_str(&reply).map_err(|e| HcError::Protocol(format!("hello: {e}")))?;
        let result = rpc_result(&reply)?;
        if result.get("framed") != Some(&Value::Bool(true))
            || result.get("generation").and_then(Value::as_u64) != Some(PROTOCOL_GENERATION)
        {
            return Err(HcError::Protocol(format!(
                "hello did not switch to framed mode on generation {PROTOCOL_GENERATION}: {result}"
            )));
        }

        let (out, out_rx) = mpsc::channel::<OutboundFrame>(WRITE_QUEUE);
        let inner = Arc::new(Inner {
            out,
            state: Mutex::new(State::default()),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
        });
        let writer = spawn_writer(write, out_rx);
        let reader_inner = inner.clone();
        let reader = tokio::spawn(async move {
            while let Ok(Some(f)) = frame::read_frame(&mut reader).await {
                dispatch(&reader_inner, f);
            }
            shut(&reader_inner);
        });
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

    #[cfg(not(unix))]
    pub async fn connect(_socket: &Path) -> Result<(Self, Value), HcError> {
        Err(HcError::Unavailable(
            "terminals need herdr-core's Unix socket; Windows named pipes are not wired yet".into(),
        ))
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    pub fn downgrade(&self) -> WeakHcClient {
        WeakHcClient {
            inner: Arc::downgrade(&self.inner),
            tasks: Arc::downgrade(&self._tasks),
        }
    }

    /// One JSON-RPC call on channel 0.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, HcError> {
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
        if let Err(e) = self
            .send_frame(0, frame::DATA, &serde_json::to_vec(&message).expect("json"))
            .await
        {
            self.inner
                .state
                .lock()
                .expect("hc state")
                .pending
                .remove(&id);
            return Err(e);
        }
        rx.await.map_err(|_| HcError::Closed)?
    }

    /// Takes the events of a stream channel (from an attach reply), including any that arrived early.
    pub fn open_stream(&self, channel: u32) -> mpsc::UnboundedReceiver<StreamEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut state = self.inner.state.lock().expect("hc state");
        let early = state.early.remove(&channel).unwrap_or_default();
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
        if self.is_closed() {
            return Err(HcError::Closed);
        }
        if let Some(ref check) = allow
            && !check()
        {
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
            self.send_frame_guarded(channel, frame::DATA, chunk, allow.clone())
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
            let _ = tx.send(event);
            if closing {
                state.streams.remove(&f.channel);
            }
        }
        None => state.early.entry(f.channel).or_default().push(event),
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
}

fn spawn_writer<W: AsyncWriteExt + Unpin + Send + 'static>(
    mut write: W,
    mut out_rx: mpsc::Receiver<OutboundFrame>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if let Some(allow) = frame.allow
                && !allow()
            {
                continue;
            }
            if write.write_all(&frame.bytes).await.is_err() {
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

    #[tokio::test]
    async fn writer_skips_already_queued_frames_after_guard_revokes() {
        // Tiny duplex buffer (64 bytes) so the first large frame blocks write_all while
        // subsequent frames sit already queued in `out_rx`.
        let (mut reader, writer_half) = tokio::io::duplex(64);
        let (tx, rx) = mpsc::channel::<OutboundFrame>(16);
        let handle = spawn_writer(writer_half, rx);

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
}
