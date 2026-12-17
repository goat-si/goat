//! LF-delimited JSON over a child's stdio: request/response matching by id plus an inbound stream
//! of every other record. Shared by the engine-helper and Pi RPC drivers.
//!
//! Framing follows v1 `provider-pi/src/server/rpc.ts:1,104-133`: split on LF only (never U+2028),
//! strip one trailing CR, drop records over the size cap and lines that are not JSON objects.
//!
//! P0-01.8 (GOAT 1 #3973): one writer task owns the child's stdin. A record that carries GOAT
//! memory goes out through a [SendGate] ([Connection::call_gated]): gated records wait for their
//! permit one at a time, in their own order, while plain records keep being written; the permit
//! is taken right before the write and held across the write and its flush only. A refused
//! record is never written ([CallError::SendRefused]); one whose caller stopped waiting (its
//! deadline passed, the call was dropped, the engine's output ended) is never written either,
//! even once permitted. A write, once begun, always finishes in the task: a caller that goes away
//! never leaves half a record on the child's stdin.
//! A caller that took its permit itself (Pi holds it across its prompt's state change) hands it
//! to the writer with the record ([Connection::send_with_permit]); the writer drops it after that
//! record's write and flush.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_engine_api::{SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SendPermit, SendRefused};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot, watch};

/// v1 caps a Pi record at two image budgets plus 8 MiB. A helper item may carry a tool's whole
/// output up to the store's read bound ([goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES], as
/// JSON; engine-helper items.ts), so a record gets 16 MiB more for the rest of that item line.
pub const MAX_RECORD_BYTES: usize =
    goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES + 16 * 1024 * 1024;

/// [CallError::NotSent] reason of a cancellable call ([Connection::call_gated_until],
/// [Connection::call_bounded_until]) whose cancel won before its write began: nothing was written.
pub const CANCELLED_BEFORE_WRITE: &str = "cancelled before the write began";

/// Cancels a cancellable call ([Connection::call_gated_until], [Connection::call_bounded_until])
/// synchronously: [Self::cancel] abandons the registered record at once if its write has not begun (the
/// writer then skips it, whoever wins the next permit or dequeue), and every record registered afterwards
/// is abandoned as it registers. One token per logical send (e.g. one turn start with its retries).
pub struct WriteCancel {
    state: Mutex<(bool, Option<Arc<AtomicU8>>)>,
    signal: watch::Sender<bool>,
}

impl Default for WriteCancel {
    fn default() -> Self {
        Self::new()
    }
}

impl WriteCancel {
    pub fn new() -> Self {
        Self {
            state: Mutex::new((false, None)),
            signal: watch::channel(false).0,
        }
    }

    /// Abandon the registered record unless its write already began; wake its caller.
    pub fn cancel(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.0 = true;
            if let Some(record) = &guard.1 {
                let _ =
                    record.compare_exchange(WAITING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst);
            }
        }
        self.signal.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.lock().map(|guard| guard.0).unwrap_or(true)
    }

    /// Track a record about to be queued; abandon it now if the token is already cancelled.
    fn register(&self, record: &Arc<AtomicU8>) {
        if let Ok(mut guard) = self.state.lock() {
            if guard.0 {
                let _ =
                    record.compare_exchange(WAITING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst);
            }
            guard.1 = Some(Arc::clone(record));
        }
    }

    /// Completes once [Self::cancel] ran.
    pub async fn cancelled(&self) {
        let mut signal = self.signal.subscribe();
        let _ = signal.wait_for(|cancelled| *cancelled).await;
    }
}

/// [WriteCancel::cancelled] when there is a token; never otherwise.
async fn cancel_signal(cancel: Option<&WriteCancel>) {
    match cancel {
        Some(cancel) => cancel.cancelled().await,
        None => std::future::pending().await,
    }
}

/// The reason a record the writer dropped unwritten gets: the token's, when it was cancelled.
fn unwritten(cancel: Option<&WriteCancel>, state: &AtomicU8) -> String {
    if state.load(Ordering::SeqCst) == ABANDONED && cancel.is_some_and(WriteCancel::is_cancelled) {
        CANCELLED_BEFORE_WRITE.to_string()
    } else {
        "engine input closed".to_string()
    }
}

/// How long [Connection::close_input] waits for the writer to end. A write stuck on a child that
/// stopped reading its stdin keeps the writer (and a send permit it holds) until the child exits,
/// so a stop gives up here and goes on to the kill.
pub const CLOSE_INPUT_BOUND: Duration = Duration::from_secs(2);

/// How a record is recognised as the answer to a request.
pub trait Dialect: Send + Sync + 'static {
    /// `Some((id, result))` when `record` answers request `id`.
    fn response(&self, record: &Value) -> Option<(String, Result<Value, RemoteError>)>;

    /// Called when a nonempty malformed record is dropped. Existing dialects ignore it.
    fn malformed(&self, _reason: &'static str) {}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    pub code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    #[error("{}", .0.message)]
    Remote(RemoteError),
    #[error("transport down: {0}")]
    Transport(String),
    #[error("no answer within {0:?}")]
    Timeout(Duration),
    /// P0-01.8: the [SendGate] refused the record; nothing was written.
    #[error("{}", SEND_REFUSED_MEMORY_WITHDRAWN)]
    SendRefused,
    /// The gated record was never written: the engine's input closed, its output ended, or the
    /// call's deadline passed while it waited for its send permit.
    #[error("not sent: {0}")]
    NotSent(String),
}

/// What the reader hands on, in order.
#[derive(Debug)]
pub enum Inbound {
    Record(Value),
    /// stdout ended (or failed). Nothing follows.
    Closed(String),
}

type Pending = HashMap<String, oneshot::Sender<Result<Value, CallError>>>;

pub struct Connection {
    /// The writer task's queue; None once the input is closed ([Self::close_input]).
    writer: Mutex<Option<mpsc::UnboundedSender<Out>>>,
    /// Set when the input is being closed or the engine's output ended.
    closing: watch::Sender<bool>,
    /// Set by the writer task when it ends (stdin dropped: the child reads EOF).
    writer_ended: watch::Receiver<bool>,
    abort_writer: tokio::task::AbortHandle,
    pending: Mutex<Pending>,
    down: Mutex<Option<String>>,
}

/// A gated record's progress, shared by its caller and the writer task.
const WAITING: u8 = 0;
/// The writer began writing it (the child may read it).
const WRITING: u8 = 1;
/// Its caller stopped waiting before the writer began: it is never written.
const ABANDONED: u8 = 2;

/// One record for the writer task.
enum Out {
    /// Written at once; `ack` gets the write's result. `permit`, when the caller took one, is
    /// held across the write and its flush and dropped right after.
    Plain {
        bytes: Vec<u8>,
        ack: oneshot::Sender<std::io::Result<()>>,
        permit: Option<SendPermit>,
        /// [Connection::call_bounded]: the record's progress, so a caller that stops waiting before the
        /// write begins keeps it from ever being written. None for every other plain record.
        state: Option<Arc<AtomicU8>>,
    },
    Gated(Gated),
}

struct Gated {
    bytes: Vec<u8>,
    gate: Arc<dyn SendGate>,
    state: Arc<AtomicU8>,
    /// Dropped without an answer when the record is never written (the writer ended).
    verdict: oneshot::Sender<Sent>,
}

/// What became of a gated record.
enum Sent {
    /// Written and flushed under its permit.
    Written,
    /// The gate refused it: nothing was written.
    Refused,
    /// The write failed part way: it may have reached the child.
    WriteFailed(String),
}

/// [Connection::call_bounded]'s drop guard: abandons the record if its write has not begun, and then
/// forgets its pending entry.
struct BoundedAbandon<'a> {
    connection: &'a Connection,
    id: String,
    state: Arc<AtomicU8>,
}

impl BoundedAbandon<'_> {
    /// True when the record is now never written; false when the writer already began it.
    fn abandon(&self) -> bool {
        self.state
            .compare_exchange(WAITING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
            || self.state.load(Ordering::SeqCst) == ABANDONED
    }
}

impl Drop for BoundedAbandon<'_> {
    fn drop(&mut self) {
        if self.abandon() {
            self.connection.forget(&self.id);
        }
    }
}

/// Marks a gated record abandoned when its caller stops waiting before the writer began it.
struct Abandon(Arc<AtomicU8>);

impl Abandon {
    /// True when the record is now never written; false when the writer already began it.
    fn abandon(&self) -> bool {
        self.0
            .compare_exchange(WAITING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
            || self.0.load(Ordering::SeqCst) == ABANDONED
    }
}

impl Drop for Abandon {
    fn drop(&mut self) {
        let _ = self.abandon();
    }
}

impl Connection {
    /// Start reading `stdout`. Responses complete their calls; everything else goes to the
    /// returned receiver, followed by one [Inbound::Closed].
    pub fn start(
        stdin: ChildStdin,
        stdout: ChildStdout,
        dialect: impl Dialect,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<Inbound>) {
        Self::start_io(stdin, stdout, dialect)
    }

    /// [Self::start] over any byte streams (tests).
    pub(crate) fn start_io<W, R>(
        stdin: W,
        stdout: R,
        dialect: impl Dialect,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<Inbound>)
    where
        W: AsyncWrite + Unpin + Send + 'static,
        R: AsyncRead + Unpin + Send + 'static,
    {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        let (ended_tx, ended_rx) = watch::channel(false);
        let connection = Arc::new(Self {
            writer: Mutex::new(Some(out_tx)),
            closing: watch::Sender::new(false),
            writer_ended: ended_rx,
            abort_writer: tokio::spawn(write_records(stdin, out_rx, ended_tx)).abort_handle(),
            pending: Mutex::new(HashMap::new()),
            down: Mutex::new(None),
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let reader = Arc::clone(&connection);
        tokio::spawn(async move {
            let reason = reader.read_loop(stdout, &dialect, &tx).await;
            reader.mark_down(&reason);
            let _ = tx.send(Inbound::Closed(reason));
        });
        (connection, rx)
    }

    async fn read_loop<R: AsyncRead + Unpin>(
        &self,
        stdout: R,
        dialect: &impl Dialect,
        tx: &mpsc::UnboundedSender<Inbound>,
    ) -> String {
        let mut reader = BufReader::with_capacity(64 * 1024, stdout);
        let mut line: Vec<u8> = Vec::new();
        let mut dropping = false;
        loop {
            let available = match reader.fill_buf().await {
                Ok([]) => return "engine closed its output".to_string(),
                Ok(bytes) => bytes,
                Err(error) => return format!("reading engine output failed: {error}"),
            };
            let (chunk, newline) = match available.iter().position(|byte| *byte == b'\n') {
                Some(at) => (&available[..at], true),
                None => (available, false),
            };
            if !dropping {
                if line.len() + chunk.len() > MAX_RECORD_BYTES {
                    line.clear();
                    dropping = true;
                } else {
                    line.extend_from_slice(chunk);
                }
            }
            let consumed = chunk.len() + usize::from(newline);
            reader.consume(consumed);
            if !newline {
                continue;
            }
            if !dropping {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if !line.iter().all(u8::is_ascii_whitespace) {
                    match serde_json::from_slice::<Value>(&line) {
                        Ok(Value::Object(map)) => {
                            let record = Value::Object(map);
                            let delivered =
                                dialect.response(&record).is_some_and(|(id, result)| {
                                    self.complete(&id, result.map_err(CallError::Remote))
                                });
                            if !delivered {
                                let _ = tx.send(Inbound::Record(record));
                            }
                        }
                        Ok(_) => dialect.malformed("record is not an object"),
                        Err(_) => dialect.malformed("record is not JSON"),
                    }
                }
            } else {
                dialect.malformed("record exceeds size limit");
            }
            line.clear();
            dropping = false;
        }
    }

    fn complete(&self, id: &str, result: Result<Value, CallError>) -> bool {
        let sender = self.pending.lock().ok().and_then(|mut map| map.remove(id));
        if let Some(sender) = sender {
            let _ = sender.send(result);
            true
        } else {
            false
        }
    }

    fn mark_down(&self, reason: &str) {
        if let Ok(mut down) = self.down.lock()
            && down.is_none()
        {
            *down = Some(reason.to_string());
        }
        let drained: Vec<_> = self
            .pending
            .lock()
            .map(|mut map| map.drain().collect())
            .unwrap_or_default();
        for (_, sender) in drained {
            let _ = sender.send(Err(CallError::Transport(reason.to_string())));
        }
        self.closing.send_replace(true);
    }

    pub fn down_reason(&self) -> Option<String> {
        self.down.lock().ok().and_then(|down| down.clone())
    }

    /// Write one record without waiting for an answer.
    pub async fn send(&self, record: &Value) -> Result<(), CallError> {
        self.send_plain(record, None).await
    }

    /// P0-01.8: [Self::send] for a record that carries GOAT memory, under `permit` (taken by the
    /// caller with [Self::permit]). The permit moves into the queued record: the writer holds it
    /// across that record's write and flush and drops it right after, also when the caller goes
    /// away while it waits for the write. A record that is never queued (the input is closed)
    /// drops it at once.
    pub async fn send_with_permit(
        &self,
        record: &Value,
        permit: SendPermit,
    ) -> Result<(), CallError> {
        self.send_plain(record, Some(permit)).await
    }

    /// A stalled retry may have written part of a line. Retire the entire
    /// stream and its queue before returning control to the session, which
    /// then stops the child. Dropping the acknowledgement alone leaves both
    /// the write and its permit live.
    pub(crate) async fn send_retry(
        &self,
        record: &Value,
        permit: Option<SendPermit>,
        timeout: Duration,
    ) -> Result<(), CallError> {
        match tokio::time::timeout(timeout, self.send_plain(record, permit)).await {
            Ok(result) => result,
            Err(_) => {
                self.mark_down("Image retry write timed out");
                self.abort_writer.abort();
                self.close_input().await;
                Err(CallError::Timeout(timeout))
            }
        }
    }

    async fn send_plain(
        &self,
        record: &Value,
        permit: Option<SendPermit>,
    ) -> Result<(), CallError> {
        if let Some(reason) = self.down_reason() {
            return Err(CallError::Transport(reason));
        }
        let bytes = encode(record)?;
        let (ack, written) = oneshot::channel();
        if !self.enqueue(Out::Plain {
            bytes,
            ack,
            permit,
            state: None,
        }) {
            return Err(CallError::Transport("engine input closed".to_string()));
        }
        match written.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(CallError::Transport(format!(
                "writing to engine failed: {error}"
            ))),
            Err(_) => Err(CallError::Transport("engine input closed".to_string())),
        }
    }

    fn enqueue(&self, out: Out) -> bool {
        self.writer
            .lock()
            .ok()
            .and_then(|writer| writer.as_ref().map(|writer| writer.send(out).is_ok()))
            .unwrap_or(false)
    }

    /// Resolves once the input is closed or closing, or the engine's output ended.
    async fn closed(&self) {
        let mut closing = self.closing.subscribe();
        let mut ended = self.writer_ended.clone();
        tokio::select! {
            _ = closing.wait_for(|closed| *closed) => {}
            _ = ended.wait_for(|ended| *ended) => {}
        }
    }

    /// P0-01.8: a permit of `gate` for a write the caller makes itself right after (Pi holds it
    /// across its prompt's state change and write). Ends without one when the gate refuses
    /// ([CallError::SendRefused]) or the engine's input closes while it waits.
    pub async fn permit(&self, gate: &Arc<dyn SendGate>) -> Result<SendPermit, CallError> {
        if let Some(reason) = self.down_reason() {
            return Err(CallError::NotSent(reason));
        }
        tokio::select! {
            permit = gate.acquire() => permit.map_err(|SendRefused| CallError::SendRefused),
            () = self.closed() => Err(CallError::NotSent("engine input closed".to_string())),
        }
    }

    /// Send `record` (which already carries `id`) and wait for its answer.
    pub async fn call(
        &self,
        id: String,
        record: &Value,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        let (tx, rx) = oneshot::channel();
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(id.clone(), tx);
        }
        // A reader that died between the down check and the insert drained nothing for us.
        if let Some(reason) = self.down_reason() {
            self.forget(&id);
            return Err(CallError::Transport(reason));
        }
        if let Err(error) = self.send(record).await {
            self.forget(&id);
            return Err(error);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CallError::Transport(
                "engine connection dropped".to_string(),
            )),
            Err(_) => {
                self.forget(&id);
                Err(CallError::Timeout(timeout))
            }
        }
    }

    /// [Self::call] under one deadline that covers the queue, the write and the answer. A record whose
    /// caller stops waiting (the deadline passes, the call is dropped) before its write begins is never
    /// written ([CallError::NotSent]); one whose write began times out as [CallError::Timeout]. It never
    /// waits behind gated records waiting for their permit. Plain [Self::call] times out only after its
    /// write, and its queued record is written whenever the writer gets to it (the native Muse driver needs
    /// the bounded form: a host that stops reading must not hold a command, nor run it after the session
    /// gave up).
    pub async fn call_bounded(
        &self,
        id: String,
        record: &Value,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        self.call_bounded_until(id, record, timeout, None).await
    }

    /// [Self::call_bounded] whose record `cancel` can abandon before its write begins (never written:
    /// [CallError::NotSent] with [CANCELLED_BEFORE_WRITE]); after that `cancel` no longer matters.
    pub async fn call_bounded_until(
        &self,
        id: String,
        record: &Value,
        timeout: Duration,
        cancel: Option<&WriteCancel>,
    ) -> Result<Value, CallError> {
        let signal = cancel_signal(cancel);
        tokio::pin!(signal);
        let mut armed = true;
        let deadline = tokio::time::Instant::now() + timeout;
        let (tx, rx) = oneshot::channel();
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(id.clone(), tx);
        }
        if let Some(reason) = self.down_reason() {
            self.forget(&id);
            return Err(CallError::NotSent(reason));
        }
        let bytes = match encode(record) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.forget(&id);
                return Err(error);
            }
        };
        let state = Arc::new(AtomicU8::new(WAITING));
        if let Some(cancel) = cancel {
            cancel.register(&state);
        }
        let (ack, written) = oneshot::channel();
        if !self.enqueue(Out::Plain {
            bytes,
            ack,
            permit: None,
            state: Some(Arc::clone(&state)),
        }) {
            self.forget(&id);
            return Err(CallError::NotSent("engine input closed".to_string()));
        }
        // Dropped with this call (its caller went away): never written unless already begun, and then
        // its pending entry goes too (no answer can come for a record never written).
        let abandon = BoundedAbandon {
            connection: self,
            id: id.clone(),
            state,
        };
        tokio::pin!(written);
        loop {
            tokio::select! {
                biased;
                outcome = &mut written => match outcome {
                    Ok(Ok(())) => break,
                    Ok(Err(error)) => {
                        self.forget(&id);
                        return Err(CallError::Transport(format!("writing to engine failed: {error}")));
                    }
                    // The writer dropped this record unwritten (cancelled) or ended before it.
                    Err(_) => {
                        self.forget(&id);
                        return Err(CallError::NotSent(unwritten(cancel, &abandon.state)));
                    }
                },
                () = tokio::time::sleep_until(deadline) => {
                    // Not begun: abandoned, and the guard forgets its entry. Begun: the entry stays for a late answer.
                    if abandon.abandon() {
                        return Err(CallError::NotSent(format!("not written within {timeout:?}")));
                    }
                    return Err(CallError::Timeout(timeout));
                }
                () = &mut signal, if armed => {
                    if abandon.abandon() {
                        return Err(CallError::NotSent(CANCELLED_BEFORE_WRITE.to_string()));
                    }
                    // The write began: the cancel came too late and the call goes on.
                    armed = false;
                }
            }
        }
        // Written: from here a dropped call keeps its pending entry until the answer comes (the answer is
        // then taken and dropped quietly) or the connection goes down (every pending entry is drained). Forgetting
        // it would make a late answer look like a response to an unknown request.
        drop(abandon);
        match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CallError::Transport(
                "engine connection dropped".to_string(),
            )),
            // Written: the entry stays, so a late answer is taken and dropped quietly (never reported as a
            // response to an unknown request).
            Err(_) => Err(CallError::Timeout(timeout)),
        }
    }

    /// [Self::call] for a record that carries GOAT memory: written only under a permit of
    /// `gate`, taken in the writer task right before the write. `timeout` covers the wait for
    /// the permit and the answer. A record refused ([CallError::SendRefused]) or never written
    /// ([CallError::NotSent]: the deadline passed or the engine's output ended while it waited)
    /// reached nothing; a record whose write began is answered like [Self::call].
    #[cfg(test)]
    pub async fn call_gated(
        &self,
        id: String,
        record: &Value,
        gate: Arc<dyn SendGate>,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        self.call_gated_until(id, record, gate, timeout, None).await
    }

    /// A gated call whose record `cancel` can abandon before its write begins (also when it lands
    /// while this call is not polled): it is then never written ([CallError::NotSent] with
    /// [CANCELLED_BEFORE_WRITE]). Once the write began, `cancel` no longer matters.
    pub async fn call_gated_until(
        &self,
        id: String,
        record: &Value,
        gate: Arc<dyn SendGate>,
        timeout: Duration,
        cancel: Option<&WriteCancel>,
    ) -> Result<Value, CallError> {
        let signal = cancel_signal(cancel);
        tokio::pin!(signal);
        let mut armed = true;
        let deadline = tokio::time::Instant::now() + timeout;
        let (tx, mut rx) = oneshot::channel();
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(id.clone(), tx);
        }
        if let Some(reason) = self.down_reason() {
            self.forget(&id);
            return Err(CallError::NotSent(reason));
        }
        let bytes = match encode(record) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.forget(&id);
                return Err(error);
            }
        };
        let state = Arc::new(AtomicU8::new(WAITING));
        if let Some(cancel) = cancel {
            cancel.register(&state);
        }
        let (verdict_tx, mut verdict) = oneshot::channel();
        let out = Out::Gated(Gated {
            bytes,
            gate,
            state: Arc::clone(&state),
            verdict: verdict_tx,
        });
        if !self.enqueue(out) {
            self.forget(&id);
            return Err(CallError::NotSent("engine input closed".to_string()));
        }
        // Dropped with this call (its caller went away): never written unless already begun.
        let abandon = Abandon(state);
        let not_sent = |this: &Self, reason: String| {
            this.forget(&id);
            Err(CallError::NotSent(reason))
        };
        loop {
            tokio::select! {
                biased;
                sent = &mut verdict => match sent {
                    Ok(Sent::Written) => break,
                    Ok(Sent::Refused) => {
                        self.forget(&id);
                        return Err(CallError::SendRefused);
                    }
                    Ok(Sent::WriteFailed(error)) => {
                        self.forget(&id);
                        return Err(CallError::Transport(format!(
                            "writing to engine failed: {error}"
                        )));
                    }
                    Err(_) => return not_sent(self, unwritten(cancel, &abandon.0)),
                },
                // The engine's output ended (or an answer came) before the writer's verdict.
                answer = &mut rx => {
                    if abandon.abandon() {
                        let reason = match answer {
                            Ok(Err(CallError::Transport(reason))) => reason,
                            _ => "engine connection dropped".to_string(),
                        };
                        return not_sent(self, reason);
                    }
                    return match answer {
                        Ok(result) => result,
                        Err(_) => Err(CallError::Transport("engine connection dropped".to_string())),
                    };
                }
                () = tokio::time::sleep_until(deadline) => {
                    if abandon.abandon() {
                        return not_sent(self, format!("no send permit within {timeout:?}"));
                    }
                    self.forget(&id);
                    return Err(CallError::Timeout(timeout));
                }
                () = &mut signal, if armed => {
                    if abandon.abandon() {
                        return not_sent(self, CANCELLED_BEFORE_WRITE.to_string());
                    }
                    // The write began: the cancel came too late and the call goes on.
                    armed = false;
                }
            }
        }
        drop(abandon);
        match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CallError::Transport(
                "engine connection dropped".to_string(),
            )),
            Err(_) => {
                self.forget(&id);
                Err(CallError::Timeout(timeout))
            }
        }
    }

    fn forget(&self, id: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(id);
        }
    }

    /// Close the engine's stdin (it reads EOF): records already queued are written first, gated
    /// records still waiting for their permit never are. Waits for the writer at most
    /// [CLOSE_INPUT_BOUND]: a write stuck on a child that stopped reading ends only when the
    /// child does, so the caller goes on to stop it.
    pub async fn close_input(&self) {
        self.closing.send_replace(true);
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
        let mut ended = self.writer_ended.clone();
        let _ = tokio::time::timeout(CLOSE_INPUT_BOUND, ended.wait_for(|ended| *ended)).await;
    }
}

fn encode(record: &Value) -> Result<Vec<u8>, CallError> {
    let mut bytes = serde_json::to_vec(record)
        .map_err(|error| CallError::Transport(format!("encoding failed: {error}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

type Acquiring =
    Pin<Box<dyn Future<Output = (Gated, Option<Result<SendPermit, SendRefused>>)> + Send>>;

/// The writer task: owns the child's stdin until the queue's sender is dropped
/// ([Connection::close_input]) or a write fails. Gated records still waiting then are never
/// written; stdin is closed on the way out, so the child reads EOF.
///
/// A permitted gated record is written before the next plain one (the acquiring branch is polled
/// first), so a permit the gate already handed over is held no longer than its own write. Order
/// invariant: a plain record queued after a gated one can be written before it; no plain record
/// refers to an unwritten gated one (a turn's id comes from the answer to its own start).
async fn write_records<W: AsyncWrite + Unpin>(
    mut stdin: W,
    mut queue: mpsc::UnboundedReceiver<Out>,
    ended: watch::Sender<bool>,
) {
    let mut waiting: VecDeque<Gated> = VecDeque::new();
    let mut acquiring: Option<Acquiring> = None;
    loop {
        if acquiring.is_none()
            && let Some(mut next) = waiting.pop_front()
        {
            acquiring = Some(Box::pin(async move {
                let gate = Arc::clone(&next.gate);
                // A caller that stops waiting ends the wait: its record is never written.
                let permit = tokio::select! {
                    permit = gate.acquire() => Some(permit),
                    () = next.verdict.closed() => None,
                };
                (next, permit)
            }));
        }
        tokio::select! {
            biased;
            (next, permit) = async {
                match acquiring.as_mut() {
                    Some(acquire) => acquire.await,
                    None => std::future::pending().await,
                }
            } => {
                acquiring = None;
                match permit {
                    // The caller stopped waiting: never written.
                    None => {}
                    Some(Err(SendRefused)) => {
                        let _ = next.verdict.send(Sent::Refused);
                    }
                    Some(Ok(permit)) => {
                        if next
                            .state
                            .compare_exchange(WAITING, WRITING, Ordering::SeqCst, Ordering::SeqCst)
                            .is_err()
                        {
                            // Its caller stopped waiting (deadline, dropped): never written.
                            drop(permit);
                            continue;
                        }
                        let written = write_record(&mut stdin, &next.bytes).await;
                        // Across the write and its flush only: the answer is awaited by the
                        // caller, never under the permit.
                        drop(permit);
                        match written {
                            Ok(()) => {
                                let _ = next.verdict.send(Sent::Written);
                            }
                            Err(error) => {
                                let _ = next.verdict.send(Sent::WriteFailed(error.to_string()));
                                break;
                            }
                        }
                    }
                }
            }
            out = queue.recv() => match out {
                Some(Out::Plain { bytes, ack, permit, state }) => {
                    if let Some(state) = state
                        && state
                            .compare_exchange(WAITING, WRITING, Ordering::SeqCst, Ordering::SeqCst)
                            .is_err()
                    {
                        // Its caller stopped waiting before the write began: never written.
                        continue;
                    }
                    let written = write_record(&mut stdin, &bytes).await;
                    // Across the write and its flush only.
                    drop(permit);
                    let failed = written.is_err();
                    let _ = ack.send(written);
                    if failed {
                        break;
                    }
                }
                Some(Out::Gated(next)) => waiting.push_back(next),
                None => break,
            },
        }
    }
    drop(acquiring);
    drop(waiting);
    drop(queue);
    let _ = stdin.shutdown().await;
    drop(stdin);
    ended.send_replace(true);
}

async fn write_record<W: AsyncWrite + Unpin>(stdin: &mut W, bytes: &[u8]) -> std::io::Result<()> {
    stdin.write_all(bytes).await?;
    stdin.flush().await
}

#[cfg(test)]
#[path = "jsonl_tests.rs"]
mod tests;
