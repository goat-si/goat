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
            pending: Mutex::new(HashMap::new()),
            down: Mutex::new(None),
        });
        tokio::spawn(write_records(stdin, out_rx, ended_tx));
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
        tokio::select! {
            biased;
            outcome = written => match outcome {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    self.forget(&id);
                    return Err(CallError::Transport(format!("writing to engine failed: {error}")));
                }
                // The writer ended before this record: it was never written.
                Err(_) => {
                    self.forget(&id);
                    return Err(CallError::NotSent("engine input closed".to_string()));
                }
            },
            () = tokio::time::sleep_until(deadline) => {
                // Not begun: abandoned, and the guard forgets its entry. Begun: the entry stays for a late answer.
                if abandon.abandon() {
                    return Err(CallError::NotSent(format!("not written within {timeout:?}")));
                }
                return Err(CallError::Timeout(timeout));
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
    pub async fn call_gated(
        &self,
        id: String,
        record: &Value,
        gate: Arc<dyn SendGate>,
        timeout: Duration,
    ) -> Result<Value, CallError> {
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
        tokio::select! {
            biased;
            sent = &mut verdict => match sent {
                Ok(Sent::Written) => {}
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
                Err(_) => return not_sent(self, "engine input closed".to_string()),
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
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, DuplexStream};
    use tokio::sync::{RwLock, Semaphore};

    /// `{"id": "...", "result": ...}` answers its request.
    struct Answers;

    impl Dialect for Answers {
        fn response(&self, record: &Value) -> Option<(String, Result<Value, RemoteError>)> {
            Some((
                record.get("id")?.as_str()?.to_owned(),
                Ok(record.get("result")?.clone()),
            ))
        }
    }

    /// A gate that never permits (a memory pause that does not end).
    struct Closed;

    #[async_trait::async_trait]
    impl SendGate for Closed {
        async fn acquire(&self) -> Result<SendPermit, SendRefused> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn bounded_calls_pass_a_gated_record_waiting_for_its_permit() {
        let (stdin, child_in) = tokio::io::duplex(1 << 16);
        let (mut child_out, stdout) = tokio::io::duplex(1 << 16);
        let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
        let gated = tokio::spawn({
            let connection = Arc::clone(&connection);
            async move {
                connection
                    .call_gated(
                        "g".into(),
                        &json!({"id":"g"}),
                        Arc::new(Closed),
                        Duration::from_secs(30),
                    )
                    .await
            }
        });
        let bounded = tokio::spawn({
            let connection = Arc::clone(&connection);
            async move {
                connection
                    .call_bounded("b".into(), &json!({"id":"b"}), Duration::from_secs(10))
                    .await
            }
        });
        let mut lines = tokio::io::BufReader::new(child_in).lines();
        let first = lines.next_line().await.unwrap().unwrap();
        assert_eq!(first, r#"{"id":"b"}"#);
        child_out
            .write_all(br#"{"id":"b","result":1}"#)
            .await
            .unwrap();
        child_out.write_all(b"\n").await.unwrap();
        assert_eq!(bounded.await.unwrap(), Ok(json!(1)));
        gated.abort();
    }

    #[tokio::test]
    async fn a_bounded_call_abandoned_before_its_write_is_never_written() {
        // A child that reads nothing: the first record fills the pipe and holds the writer.
        let (stdin, mut child_in) = tokio::io::duplex(64);
        let (_child_out, stdout) = tokio::io::duplex(1024);
        let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
        let big = json!({"id":"first","pad":"x".repeat(256)});
        let small = json!({"id":"second"});
        // join! polls in order: "first" is queued (synchronously, on its first poll) before "second".
        let (first, second) = tokio::join!(
            connection.call_bounded("first".into(), &big, Duration::from_millis(200)),
            connection.call_bounded("second".into(), &small, Duration::from_millis(200)),
        );
        assert!(matches!(second, Err(CallError::NotSent(_))), "{second:?}");
        assert!(matches!(first, Err(CallError::Timeout(_))), "{first:?}");
        // Now the child reads everything to EOF: only the first record was ever written.
        let closer = tokio::spawn({
            let connection = Arc::clone(&connection);
            async move { connection.close_input().await }
        });
        let mut seen = String::new();
        tokio::time::timeout(Duration::from_secs(5), child_in.read_to_string(&mut seen))
            .await
            .expect("the writer ends after the queue")
            .expect("readable");
        closer.await.unwrap();
        assert!(seen.contains(r#""first""#), "{seen}");
        assert!(!seen.contains(r#""second""#), "{seen}");
    }

    #[tokio::test]
    async fn an_aborted_bounded_call_never_written_leaves_no_pending_entry() {
        let (stdin, _child_in) = tokio::io::duplex(64);
        let (_child_out, stdout) = tokio::io::duplex(1024);
        let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
        let big = json!({"id":"first","pad":"x".repeat(256)});
        let small = json!({"id":"second"});
        {
            let first = connection.call_bounded("first".into(), &big, Duration::from_secs(30));
            let second = connection.call_bounded("second".into(), &small, Duration::from_secs(30));
            tokio::pin!(first, second);
            // "first" alone first: it starts writing and blocks on the full pipe; then "second", which waits
            // behind it in the queue.
            let _ = tokio::time::timeout(Duration::from_millis(50), &mut first).await;
            let _ = tokio::time::timeout(Duration::from_millis(50), &mut second).await;
        }
        let pending: Vec<String> = connection.pending.lock().unwrap().keys().cloned().collect();
        assert_eq!(pending, ["first"], "the unwritten call left nothing behind");
    }

    #[tokio::test]
    async fn a_late_answer_to_a_timed_out_bounded_call_is_taken_quietly() {
        let (stdin, child_in) = tokio::io::duplex(1 << 16);
        let (mut child_out, stdout) = tokio::io::duplex(1 << 16);
        let (connection, mut inbound) = Connection::start_io(stdin, stdout, Answers);
        let late = connection
            .call_bounded(
                "late".into(),
                &json!({"id":"late"}),
                Duration::from_millis(100),
            )
            .await;
        assert!(matches!(late, Err(CallError::Timeout(_))), "{late:?}");
        let mut lines = tokio::io::BufReader::new(child_in).lines();
        assert_eq!(
            lines.next_line().await.unwrap().unwrap(),
            r#"{"id":"late"}"#
        );
        child_out
            .write_all(br#"{"id":"late","result":1}"#)
            .await
            .unwrap();
        child_out
            .write_all(
                b"
",
            )
            .await
            .unwrap();
        child_out.write_all(br#"{"note":"after"}"#).await.unwrap();
        child_out
            .write_all(
                b"
",
            )
            .await
            .unwrap();
        // The late answer completed nothing visible; the next record is the first one handed on.
        match tokio::time::timeout(Duration::from_secs(5), inbound.recv())
            .await
            .unwrap()
        {
            Some(Inbound::Record(record)) => assert_eq!(record, json!({"note":"after"})),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn malformed_hook_reports_only_dropped_nonempty_records() {
        struct Reporting(mpsc::UnboundedSender<&'static str>);
        impl Dialect for Reporting {
            fn response(&self, _: &Value) -> Option<(String, Result<Value, RemoteError>)> {
                None
            }
            fn malformed(&self, reason: &'static str) {
                let _ = self.0.send(reason);
            }
        }
        let (stdin, _child_in) = tokio::io::duplex(64);
        let (mut child_out, stdout) = tokio::io::duplex(1024);
        let (tx, mut errors) = mpsc::unbounded_channel();
        let (_connection, mut inbound) = Connection::start_io(stdin, stdout, Reporting(tx));
        child_out
            .write_all(b"\n \t\r\nnope\n42\n{}\r\n")
            .await
            .unwrap();
        assert_eq!(errors.recv().await, Some("record is not JSON"));
        assert_eq!(errors.recv().await, Some("record is not an object"));
        assert!(matches!(inbound.recv().await, Some(Inbound::Record(_))));
        assert!(errors.try_recv().is_err());
    }

    /// Permits once `allow` has one; each permit holds a read guard of `fence` (the host's
    /// memory send fence), so a pause (`fence.write()`) waits for it.
    struct FenceGate {
        allow: Semaphore,
        fence: Arc<RwLock<()>>,
    }

    #[async_trait::async_trait]
    impl SendGate for FenceGate {
        async fn acquire(&self) -> Result<SendPermit, SendRefused> {
            self.allow.acquire().await.expect("open").forget();
            Ok(SendPermit::new(Arc::clone(&self.fence).read_owned().await))
        }
    }

    fn gate(permits: usize) -> (Arc<FenceGate>, Arc<RwLock<()>>) {
        let fence = Arc::new(RwLock::new(()));
        let gate = Arc::new(FenceGate {
            allow: Semaphore::new(permits),
            fence: Arc::clone(&fence),
        });
        (gate, fence)
    }

    /// A connection whose child is this test: it reads what was written (`child_in`) and
    /// answers on `child_out`.
    fn connection(buffer: usize) -> (Arc<Connection>, DuplexStream, DuplexStream) {
        let (stdin, child_in) = tokio::io::duplex(buffer);
        let (child_out, stdout) = tokio::io::duplex(1 << 16);
        let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
        (connection, child_in, child_out)
    }

    async fn bounded<T>(what: &str, future: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), future)
            .await
            .unwrap_or_else(|_| panic!("timed out: {what}"))
    }

    /// A gated call whose deadline passes while it waits for its permit is never written, also
    /// once the gate permits later; it answers NotSent (nothing reached the child).
    #[tokio::test]
    async fn a_gated_call_past_its_deadline_is_never_written() {
        let (connection, child_in, _child_out) = connection(1 << 16);
        let (gate, _fence) = gate(0);
        let answer = connection
            .call_gated(
                "g".into(),
                &json!({"id": "g", "method": "gated"}),
                Arc::clone(&gate) as Arc<dyn SendGate>,
                Duration::from_millis(50),
            )
            .await;
        assert!(matches!(answer, Err(CallError::NotSent(_))), "{answer:?}");
        gate.allow.add_permits(1);
        connection.send(&json!({"method": "plain"})).await.unwrap();
        connection.close_input().await;
        let mut lines = tokio::io::BufReader::new(child_in).lines();
        assert_eq!(
            bounded("the plain line", lines.next_line()).await.unwrap(),
            Some(json!({"method": "plain"}).to_string())
        );
        assert_eq!(
            bounded("EOF", lines.next_line()).await.unwrap(),
            None,
            "only the plain line was written"
        );
    }

    /// Turning memory off while a gated write is under way (the child reads it slowly) waits
    /// for that write and its flush: the pause queues behind the permit and gets the fence only
    /// once the whole record is written.
    #[tokio::test]
    async fn a_memory_pause_waits_for_a_slow_gated_write() {
        // A pipe much shorter than the record: the write waits for the child to read.
        let (connection, mut child_in, mut child_out) = connection(64);
        let (gate, fence) = gate(1);
        let record = json!({"id": "g", "method": "gated", "pad": "x".repeat(8192)});
        let call = tokio::spawn({
            let connection = Arc::clone(&connection);
            let gate = Arc::clone(&gate) as Arc<dyn SendGate>;
            let record = record.clone();
            async move {
                connection
                    .call_gated("g".into(), &record, gate, Duration::from_secs(30))
                    .await
            }
        });
        let mut first = [0u8; 16];
        let read = bounded("the gated write to begin", child_in.read(&mut first))
            .await
            .unwrap();
        assert!(read > 0);
        assert!(fence.try_read().is_ok(), "no pause yet");
        let pause = tokio::spawn({
            let fence = Arc::clone(&fence);
            async move { drop(fence.write_owned().await) }
        });
        // The pause queued: it holds the fence's free permits and waits for the write's one.
        bounded("the pause to queue", async {
            while fence.try_read().is_ok() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(
            !pause.is_finished(),
            "the pause waits for the write under way"
        );
        // The child reads the rest: the write and its flush end, the permit goes, the pause runs.
        let mut rest = Vec::new();
        let mut reader = tokio::io::BufReader::new(child_in);
        bounded(
            "the rest of the record",
            reader.read_until(b'\n', &mut rest),
        )
        .await
        .unwrap();
        let mut whole = first[..read].to_vec();
        whole.extend_from_slice(&rest);
        assert_eq!(
            serde_json::from_slice::<Value>(&whole).unwrap(),
            record,
            "the whole record was written"
        );
        bounded("the pause after the write", pause).await.unwrap();
        child_out
            .write_all(b"{\"id\":\"g\",\"result\":true}\n")
            .await
            .unwrap();
        assert_eq!(
            bounded("the answer", call).await.unwrap(),
            Ok(Value::Bool(true))
        );
    }

    /// P0-01.8 review P3: a permit sent with a plain record ([Connection::send_with_permit]) is
    /// held by the writer across that record's write and flush, also when its caller goes away
    /// while the write is under way: a pause waits for the whole record.
    #[tokio::test]
    async fn a_permit_sent_with_a_record_is_held_across_its_whole_write() {
        let (connection, mut child_in, _child_out) = connection(64);
        let (gate, fence) = gate(1);
        let permit = gate.acquire().await.expect("permitted");
        let record = json!({"type": "prompt", "pad": "x".repeat(8192)});
        let caller = tokio::spawn({
            let connection = Arc::clone(&connection);
            let record = record.clone();
            async move { connection.send_with_permit(&record, permit).await }
        });
        let mut first = [0u8; 16];
        let read = bounded("the write to begin", child_in.read(&mut first))
            .await
            .unwrap();
        assert!(read > 0);
        // The caller goes away mid-write (its turn start was dropped).
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        assert!(
            fence.try_write().is_err(),
            "the permit stays with the write under way"
        );
        let mut rest = Vec::new();
        let mut reader = tokio::io::BufReader::new(child_in);
        bounded(
            "the rest of the record",
            reader.read_until(b'\n', &mut rest),
        )
        .await
        .unwrap();
        let mut whole = first[..read].to_vec();
        whole.extend_from_slice(&rest);
        assert_eq!(serde_json::from_slice::<Value>(&whole).unwrap(), record);
        bounded("the permit to go after the write", async {
            drop(fence.write().await);
        })
        .await;
    }

    /// P0-01.8 review P3: closing the input while a write is stuck (the child stopped reading
    /// its stdin) gives up after a bound, so a stop goes on to the kill.
    #[tokio::test(start_paused = true)]
    async fn closing_the_input_gives_up_on_a_stuck_write() {
        let (connection, mut child_in, _child_out) = connection(64);
        let stuck = tokio::spawn({
            let connection = Arc::clone(&connection);
            async move {
                connection
                    .send(&json!({"type": "prompt", "pad": "x".repeat(8192)}))
                    .await
            }
        });
        // The write began; the child reads no more of it.
        let mut first = [0u8; 16];
        assert!(child_in.read(&mut first).await.unwrap() > 0);
        tokio::time::timeout(Duration::from_secs(60), connection.close_input())
            .await
            .expect("close_input is bounded");
        stuck.abort();
    }
}
