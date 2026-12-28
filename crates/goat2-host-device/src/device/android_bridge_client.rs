//! The host's end of one `goat2-android-bridge/v1` stream: one reader and one writer task, bounded
//! queues and frames, and a deadline on every call.
//!
//! The fence is the part that matters. `paused` and `revoked` from the phone raise it in the reader,
//! before the frame is handed to anyone, and the host raises it for its own pauses and lost control
//! leases. The writer reads it again right before each frame, with nothing awaited in between, so an
//! operation that was already waiting is dropped instead of sent. An operation carries the number of
//! pauses it was admitted under ([ControlPass]), so a resume does not bring it back either. A frame can
//! also wait on its way, where nothing here can take it back. So it names the phone's own pause epoch,
//! and the phone refuses one from before a pause.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use goat2_phone::DisconnectCause;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};

use super::android_bridge_protocol::{
    BridgeCommand, BridgeEvent, BridgeEventKind, BridgeInbound, BridgeRequest, BridgeWireError,
    ControlAction, ControlStateResult, HealthResult, safe_code,
};

/// Largest frame accepted from a phone: a [super::phone_relay::RELAY_FRAME_MAX_BYTES] picture in
/// base64 with its envelope fits.
pub const MAX_INBOUND_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Largest frame sent to a phone.
pub const MAX_OUTBOUND_FRAME_BYTES: usize = 256 * 1024;
/// Most calls waiting for one phone.
const MAX_IN_FLIGHT: usize = 32;
/// How long one frame may take to leave this host.
const WRITE_DEADLINE: Duration = Duration::from_secs(10);
/// How long the reader may still read after a frame could not be sent.
const LAST_WORDS: Duration = Duration::from_secs(1);

pub type FrameSink = Pin<Box<dyn Sink<String, Error = ()> + Send>>;
/// Frames from the phone. An `Err` (broken, too large) ends the connection and says why.
pub type FrameStream = Pin<Box<dyn Stream<Item = Result<Vec<u8>, DisconnectCause>> + Send>>;

/// Why an operation did not complete. It carries codes only, never text from the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeError {
    pub code: String,
    /// The request may have reached the phone and its effect is not known.
    pub maybe_sent: bool,
    pub retryable: bool,
    /// Why the phone, or the service on it that this needs, is away.
    pub cause: Option<DisconnectCause>,
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "android bridge: {}", self.code)
    }
}

impl std::error::Error for BridgeError {}

impl BridgeError {
    /// Refused on this host: nothing was sent.
    pub fn refused(code: &str) -> Self {
        Self {
            code: code.to_owned(),
            maybe_sent: false,
            retryable: false,
            cause: None,
        }
    }

    fn away(code: &str, cause: DisconnectCause) -> Self {
        Self {
            cause: Some(cause),
            ..Self::refused(code)
        }
    }

    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }

    fn unknown(code: &str) -> Self {
        Self {
            code: code.to_owned(),
            maybe_sent: true,
            retryable: false,
            cause: None,
        }
    }
}

/// What an operation that acts on the phone was admitted with. Taken when the operation comes in, before it waits for
/// anything, and compared again right before each frame of it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlPass {
    epoch: u64,
    pauses: u64,
    /// The phone's own count of its pauses. None from an app that does not say.
    phone_epoch: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FenceLevel {
    Open,
    Paused,
    Revoked,
    Closed,
}

/// A level and the number of pauses so far, so a new pause is seen even when a resume came between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FenceMark {
    pub level: FenceLevel,
    pauses: u64,
}

impl FenceMark {
    /// Before anything happened.
    pub const START: Self = Self {
        level: FenceLevel::Open,
        pauses: 0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FenceState {
    paused: bool,
    /// Kept when the connection closes: what the phone said last still counts.
    revoked: bool,
    closed: bool,
    /// Counts pauses, so a resume that was asked for before a newer pause does not undo it.
    pauses: u64,
    /// The control epoch input may carry (see `PhoneDriver::fence_control`).
    live_epoch: Option<u64>,
    /// The last pause epoch the phone named.
    phone_epoch: Option<u64>,
    /// Why the connection ended: the first reason counts, the others follow from it.
    cause: Option<DisconnectCause>,
}

impl FenceState {
    fn level(&self) -> FenceLevel {
        match self {
            Self { closed: true, .. } => FenceLevel::Closed,
            Self { revoked: true, .. } => FenceLevel::Revoked,
            Self { paused: true, .. } => FenceLevel::Paused,
            _ => FenceLevel::Open,
        }
    }

    fn mark(&self) -> FenceMark {
        FenceMark {
            level: self.level(),
            pauses: self.pauses,
        }
    }
}

struct Fence(watch::Sender<FenceState>);

impl Fence {
    fn new() -> Self {
        Self(
            watch::channel(FenceState {
                paused: false,
                revoked: false,
                closed: false,
                pauses: 0,
                live_epoch: None,
                phone_epoch: None,
                cause: None,
            })
            .0,
        )
    }

    fn get(&self) -> FenceState {
        *self.0.borrow()
    }

    /// Raises the level; never lowers it.
    fn raise(&self, level: FenceLevel) {
        self.0.send_modify(|s| match level {
            FenceLevel::Open => {}
            // A connection that is over takes no new pause; the ones it had still count.
            FenceLevel::Paused if s.closed => {}
            FenceLevel::Paused => {
                s.paused = true;
                s.pauses += 1;
            }
            FenceLevel::Revoked => {
                s.revoked = true;
                s.cause.get_or_insert(DisconnectCause::RevokedOnPhone);
            }
            // See [Self::close].
            FenceLevel::Closed => {}
        });
    }

    fn close(&self, cause: DisconnectCause) {
        self.0.send_modify(|s| {
            s.closed = true;
            s.cause.get_or_insert(cause);
        });
    }

    /// Takes the pause epoch out of what the phone says. It only grows.
    fn note_phone_epoch(&self, said: Option<&Value>) {
        let epoch = said
            .and_then(|v| v.get("pauseEpoch"))
            .and_then(Value::as_u64);
        if epoch.is_some() {
            self.0
                .send_modify(|s| s.phone_epoch = s.phone_epoch.max(epoch));
        }
    }

    /// The reason this host is about to end the connection for, before the phone reacts to it.
    fn will_end(&self, cause: DisconnectCause) {
        self.0.send_modify(|s| {
            s.cause.get_or_insert(cause);
        });
    }

    /// Lifts the pause, unless anything paused, revoked or closed the connection since `pauses` was
    /// read.
    fn finish_resume(&self, pauses: u64) -> bool {
        let mut done = false;
        self.0.send_if_modified(|s| {
            done = !s.closed && !s.revoked && s.pauses == pauses;
            done && std::mem::take(&mut s.paused)
        });
        done
    }

    fn admit(&self, epoch: u64) -> Result<ControlPass, BridgeError> {
        let state = self.get();
        let pass = ControlPass {
            epoch,
            pauses: state.pauses,
            phone_epoch: state.phone_epoch,
        };
        Self::check_state(&state, true, Some(pass))?;
        Ok(pass)
    }

    fn check(&self, control: bool, pass: Option<ControlPass>) -> Result<(), BridgeError> {
        Self::check_state(&self.get(), control, pass)
    }

    fn check_state(
        state: &FenceState,
        control: bool,
        pass: Option<ControlPass>,
    ) -> Result<(), BridgeError> {
        match state.level() {
            FenceLevel::Closed => {
                let cause = state.cause.unwrap_or(DisconnectCause::LinkDropped);
                return Err(BridgeError::away("disconnected", cause).retryable());
            }
            FenceLevel::Revoked => {
                let cause = state.cause.unwrap_or(DisconnectCause::RevokedOnPhone);
                return Err(BridgeError::away("revoked", cause));
            }
            FenceLevel::Paused if control => return Err(BridgeError::refused("paused")),
            _ => {}
        }
        // A pause that was lifted again still ends what was admitted before it.
        let holds = |p: ControlPass| Some(p.epoch) == state.live_epoch && p.pauses == state.pauses;
        if control && !pass.is_some_and(holds) {
            return Err(BridgeError::refused("control_lost"));
        }
        Ok(())
    }
}

const QUEUED: u8 = 0;
const WRITING: u8 = 1;
const ABANDONED: u8 = 2;

struct Outgoing {
    frame: String,
    control: bool,
    pass: Option<ControlPass>,
    id: String,
    progress: Arc<AtomicU8>,
}

type Answer = Result<Value, BridgeError>;
type Pending = Arc<StdMutex<HashMap<String, Waiting>>>;

struct Waiting {
    tx: oneshot::Sender<Answer>,
    /// The phone checks for a pause once more after it opened an app, so there a `paused` or
    /// `revoked` answer does not mean that nothing happened.
    checked_after: bool,
}

/// Removes a call that nobody waits for any more; one that was not written yet is never written.
struct CallGuard {
    pending: Pending,
    id: String,
    progress: Arc<AtomicU8>,
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        let _ =
            self.progress
                .compare_exchange(QUEUED, ABANDONED, Ordering::SeqCst, Ordering::SeqCst);
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.id);
    }
}

/// Called in the reader for each event, after the fence took it. Must not block.
pub type EventHook = Arc<dyn Fn(&BridgeEvent) + Send + Sync>;

/// One connected phone. Only [super::android_bridge_session::AndroidBridgeSession] holds it, so no
/// operation goes out without that session's checks.
pub struct AndroidBridgeClient {
    out: mpsc::Sender<Outgoing>,
    pending: Pending,
    fence: Arc<Fence>,
    next_id: AtomicU64,
    tasks: [tokio::task::AbortHandle; 2],
}

impl Drop for AndroidBridgeClient {
    fn drop(&mut self) {
        self.close(DisconnectCause::ClosedByHost);
    }
}

impl AndroidBridgeClient {
    pub fn start(sink: FrameSink, stream: FrameStream, on_event: EventHook) -> Self {
        let (out, queue) = mpsc::channel(MAX_IN_FLIGHT);
        let pending: Pending = Arc::default();
        let fence = Arc::new(Fence::new());
        let reader = tokio::spawn(read_loop(stream, pending.clone(), fence.clone(), on_event));
        let writer = tokio::spawn(write_loop(sink, queue, pending.clone(), fence.clone()));
        Self {
            out,
            pending,
            fence,
            next_id: AtomicU64::new(1),
            tasks: [reader.abort_handle(), writer.abort_handle()],
        }
    }

    /// Ends the connection. Calls still waiting end with an unknown outcome.
    pub fn close(&self, cause: DisconnectCause) {
        self.fence.close(cause);
        for task in &self.tasks {
            task.abort();
        }
        fail_pending(&self.pending, &self.fence, "disconnected");
    }

    pub fn will_end(&self, cause: DisconnectCause) {
        self.fence.will_end(cause);
    }

    /// Why the connection ended, or why it will. None while it stands.
    pub fn cause(&self) -> Option<DisconnectCause> {
        self.fence.get().cause
    }

    pub fn level(&self) -> FenceLevel {
        self.fence.get().level()
    }

    /// Whether the phone revoked this host, also after the connection closed.
    pub fn is_revoked(&self) -> bool {
        self.fence.get().revoked
    }

    /// Whether a pause was not lifted, also after the connection closed.
    pub fn is_paused(&self) -> bool {
        self.fence.get().paused
    }

    #[cfg(test)]
    pub fn mark(&self) -> FenceMark {
        self.fence.get().mark()
    }

    /// Waits until something changed after `last`. The sender lives as long as the client.
    pub async fn level_changed(&self, last: FenceMark) -> FenceMark {
        let mut rx = self.fence.0.subscribe();
        match rx.wait_for(|s| s.mark() != last).await {
            Ok(state) => state.mark(),
            Err(_) => FenceMark {
                level: FenceLevel::Closed,
                ..last
            },
        }
    }

    /// The host paused this phone.
    pub fn raise_pause(&self) {
        self.fence.raise(FenceLevel::Paused);
    }

    pub fn raise_revoked(&self) {
        self.fence.raise(FenceLevel::Revoked);
        fail_pending(&self.pending, &self.fence, "revoked");
    }

    /// The control epoch input may carry from now on.
    pub fn set_live_epoch(&self, epoch: Option<u64>) {
        self.fence.0.send_modify(|s| s.live_epoch = epoch);
    }

    /// Admits an operation that acts on the phone under the control lease `epoch`.
    pub fn admit(&self, epoch: u64) -> Result<ControlPass, BridgeError> {
        self.fence.admit(epoch)
    }

    pub fn check_control(&self, pass: ControlPass) -> Result<(), BridgeError> {
        self.fence.check(true, Some(pass))
    }

    /// Sends one operation and reads its typed answer. Operations that act on the phone need a `pass`.
    pub async fn call<T: DeserializeOwned>(
        &self,
        command: BridgeCommand,
        pass: Option<ControlPass>,
        deadline: Duration,
    ) -> Result<T, BridgeError> {
        let sent = command.is_control();
        let value = self.call_raw(command, pass, deadline).await?;
        serde_json::from_value(value).map_err(|_| BridgeError {
            code: "invalid_response".to_owned(),
            maybe_sent: sent,
            retryable: false,
            cause: None,
        })
    }

    pub async fn call_raw(
        &self,
        command: BridgeCommand,
        pass: Option<ControlPass>,
        deadline: Duration,
    ) -> Answer {
        let control = command.is_control();
        let checked_after = matches!(command, BridgeCommand::OpenApp { .. });
        self.fence.check(control, pass)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        let operation_id = match &command {
            BridgeCommand::NotificationReply { operation_id, .. } => Some(operation_id.clone()),
            _ => None,
        };
        let frame = serde_json::to_string(&BridgeRequest {
            id: id.clone(),
            command,
            operation_id,
            pause_epoch: pass.and_then(|p| p.phone_epoch),
        })
        .map_err(|_| BridgeError::refused("invalid_request"))?;
        if frame.len() > MAX_OUTBOUND_FRAME_BYTES {
            return Err(BridgeError::refused("request_too_large"));
        }
        let (tx, rx) = oneshot::channel();
        let progress = Arc::new(AtomicU8::new(QUEUED));
        {
            let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            if pending.len() >= MAX_IN_FLIGHT {
                return Err(BridgeError::refused("busy").retryable());
            }
            pending.insert(id.clone(), Waiting { tx, checked_after });
        }
        let _guard = CallGuard {
            pending: self.pending.clone(),
            id: id.clone(),
            progress: progress.clone(),
        };
        // close() may have emptied the map before this call got in.
        self.fence.check(control, pass)?;
        self.out
            .try_send(Outgoing {
                frame,
                control,
                pass,
                id,
                progress: progress.clone(),
            })
            .map_err(|_| BridgeError::refused("busy").retryable())?;
        let answer = match tokio::time::timeout(deadline, rx).await {
            Ok(Ok(answer)) => answer,
            // Dropped without an answer, or too late: it only counts as unsent if it never started.
            Ok(Err(_)) | Err(_) => {
                let unsent = progress
                    .compare_exchange(QUEUED, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                    || progress.load(Ordering::SeqCst) == ABANDONED;
                Err(if unsent {
                    BridgeError::refused("timeout").retryable()
                } else {
                    BridgeError::unknown("timeout")
                })
            }
        };
        // A read changes nothing on the phone, however it ends.
        answer.map_err(|err| {
            let maybe_sent = err.maybe_sent && control;
            BridgeError {
                maybe_sent,
                retryable: err.retryable && !maybe_sent,
                ..err
            }
        })
    }

    pub async fn health(&self, deadline: Duration) -> Result<HealthResult, BridgeError> {
        let health: HealthResult = self.call(BridgeCommand::Health {}, None, deadline).await?;
        if health.revoked {
            self.raise_revoked();
        } else if health.paused && self.level() == FenceLevel::Open {
            self.fence.raise(FenceLevel::Paused);
        }
        Ok(health)
    }

    /// How often this connection was paused so far. A resume belongs to the count it started from.
    pub fn pauses(&self) -> u64 {
        self.fence.get().pauses
    }

    /// Asks the phone to resume. Ok when the phone says it is running; the fence stays as it is until
    /// [Self::finish_resume]. A pause pressed on the phone can only be lifted there: the phone then
    /// answers `paused`.
    pub async fn ask_resume(&self, deadline: Duration) -> Result<(), BridgeError> {
        let state: ControlStateResult = self
            .call(
                BridgeCommand::ControlState {
                    action: ControlAction::Resume,
                },
                None,
                deadline,
            )
            .await?;
        if state.revoked {
            self.raise_revoked();
            return Err(BridgeError::away(
                "revoked",
                DisconnectCause::RevokedOnPhone,
            ));
        }
        if state.paused {
            return Err(BridgeError::refused("paused"));
        }
        Ok(())
    }

    /// Opens the fence for a resume that began at `pauses`. False when a newer pause arrived since.
    pub fn finish_resume(&self, pauses: u64) -> bool {
        self.fence.finish_resume(pauses)
    }
}

fn fail_pending(pending: &Pending, fence: &Fence, code: &str) {
    let cause = fence.get().cause;
    let waiting = std::mem::take(&mut *pending.lock().unwrap_or_else(|p| p.into_inner()));
    for (_, Waiting { tx, .. }) in waiting {
        // The reader cannot tell which of these were written; the caller's progress flag can, but a
        // lost connection is reported as unknown for all of them, which is the safe reading.
        let _ = tx.send(Err(BridgeError {
            cause,
            ..BridgeError::unknown(code)
        }));
    }
}

async fn read_loop(
    mut stream: FrameStream,
    pending: Pending,
    fence: Arc<Fence>,
    on_event: EventHook,
) {
    let ended = loop {
        let frame = match stream.next().await {
            Some(Ok(frame)) if frame.len() <= MAX_INBOUND_FRAME_BYTES => frame,
            Some(Ok(_)) => break DisconnectCause::ProtocolError,
            Some(Err(cause)) => break cause,
            None => break DisconnectCause::LinkDropped,
        };
        let Some(inbound) = BridgeInbound::parse(&frame) else {
            tracing::warn!(
                bytes = frame.len(),
                "android bridge: unreadable frame ignored"
            );
            continue;
        };
        match inbound {
            BridgeInbound::Event(event) => {
                fence.note_phone_epoch(Some(&event.payload));
                let says =
                    |key: &str| event.payload.get(key).and_then(Value::as_bool) == Some(true);
                match event.event {
                    BridgeEventKind::Paused => fence.raise(FenceLevel::Paused),
                    BridgeEventKind::Revoked => {
                        fence.raise(FenceLevel::Revoked);
                        fail_pending(&pending, &fence, "revoked");
                    }
                    // Only ever closes the fence. Opening it takes a resume from this host.
                    BridgeEventKind::ServiceState if says("revoked") => {
                        fence.raise(FenceLevel::Revoked);
                        fail_pending(&pending, &fence, "revoked");
                    }
                    BridgeEventKind::ServiceState if says("paused") => {
                        fence.raise(FenceLevel::Paused);
                    }
                    _ => {}
                }
                on_event(&event);
            }
            BridgeInbound::Response(response) => {
                fence.note_phone_epoch(response.result.as_ref());
                let waiting = pending
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&response.id);
                let answer = if response.ok {
                    Ok(response.result.unwrap_or(Value::Null))
                } else {
                    let error = response.error.as_ref();
                    let (code, may_have_acted) = safe_code(error.map_or("", |e| &e.code));
                    let retryable = error.is_some_and(|e| e.retryable);
                    match code {
                        "revoked" => fence.raise(FenceLevel::Revoked),
                        "paused" if fence.get().level() == FenceLevel::Open => {
                            fence.raise(FenceLevel::Paused);
                        }
                        _ => {}
                    }
                    Err(BridgeError {
                        code: code.to_owned(),
                        maybe_sent: may_have_acted
                            || (matches!(code, "paused" | "revoked")
                                && waiting.as_ref().is_some_and(|w| w.checked_after)),
                        retryable,
                        cause: match code {
                            "revoked" => Some(DisconnectCause::RevokedOnPhone),
                            _ => error.and_then(BridgeWireError::missing_service),
                        },
                    })
                };
                if let Some(Waiting { tx, .. }) = waiting {
                    let _ = tx.send(answer);
                }
            }
        }
    };
    fence.close(ended);
    fail_pending(&pending, &fence, "disconnected");
}

async fn write_loop(
    mut sink: FrameSink,
    mut queue: mpsc::Receiver<Outgoing>,
    pending: Pending,
    fence: Arc<Fence>,
) {
    let mut ended = DisconnectCause::ClosedByHost;
    while let Some(out) = queue.recv().await {
        if out
            .progress
            .compare_exchange(QUEUED, WRITING, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            continue;
        }
        // Nothing awaits between this check and the first byte.
        if let Err(refused) = fence.check(out.control, out.pass) {
            let waiting = pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&out.id);
            if let Some(Waiting { tx, .. }) = waiting {
                let _ = tx.send(Err(refused));
            }
            continue;
        }
        ended = match tokio::time::timeout(WRITE_DEADLINE, sink.send(out.frame)).await {
            Ok(Ok(())) => continue,
            Ok(Err(())) => DisconnectCause::LinkDropped,
            Err(_) => DisconnectCause::LinkStalled,
        };
        // The phone may have said why it hung up: let the reader get to the end first.
        let mut closed = fence.0.subscribe();
        let _ = tokio::time::timeout(LAST_WORDS, closed.wait_for(|s| s.closed)).await;
        break;
    }
    fence.close(ended);
    fail_pending(&pending, &fence, "disconnected");
    let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
}

/// Frames over an upgraded axum WebSocket. Set the message limit to [MAX_INBOUND_FRAME_BYTES] on the
/// upgrade.
pub fn websocket_frames(socket: axum::extract::ws::WebSocket) -> (FrameSink, FrameStream) {
    use axum::extract::ws::Message;
    let (tx, rx) = socket.split();
    let sink = tx
        .sink_map_err(|_| ())
        .with(|text: String| std::future::ready(Ok::<_, ()>(Message::Text(text.into()))));
    let stream = rx
        .take_while(|m| std::future::ready(!matches!(m, Ok(Message::Close(_)))))
        .filter_map(|message| {
            std::future::ready(match message {
                Ok(Message::Text(text)) => Some(Ok(text.as_bytes().to_vec())),
                Ok(Message::Binary(_)) => Some(Err(DisconnectCause::ProtocolError)),
                Err(_) => Some(Err(DisconnectCause::LinkDropped)),
                Ok(_) => None,
            })
        });
    (Box::pin(sink), Box::pin(stream))
}

/// Frames over a raw byte stream (a Pen 2 stream without a WebSocket): one JSON object per line.
pub fn line_frames<S>(io: S) -> (FrameSink, FrameStream)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (read, write) = tokio::io::split(io);
    let sink = futures_util::sink::unfold(write, |mut write, mut line: String| async move {
        line.push('\n');
        write.write_all(line.as_bytes()).await.map_err(|_| ())?;
        write.flush().await.map_err(|_| ())?;
        Ok::<_, ()>(write)
    });
    let stream =
        futures_util::stream::unfold(Some(tokio::io::BufReader::new(read)), |reader| async move {
            let mut reader = reader?;
            let mut line = Vec::new();
            let limit = MAX_INBOUND_FRAME_BYTES as u64 + 1;
            match (&mut reader).take(limit).read_until(b'\n', &mut line).await {
                Ok(0) => None,
                Ok(_) if line.last() == Some(&b'\n') => {
                    line.pop();
                    Some((Ok(line), Some(reader)))
                }
                Ok(_) if line.len() as u64 >= limit => {
                    Some((Err(DisconnectCause::ProtocolError), None))
                }
                // Cut off.
                Ok(_) | Err(_) => Some((Err(DisconnectCause::LinkDropped), None)),
            }
        });
    (Box::pin(sink), Box::pin(stream))
}

#[cfg(test)]
#[path = "android_bridge_client_tests.rs"]
mod tests;
