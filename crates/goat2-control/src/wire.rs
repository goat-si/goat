//! The `goat2-raft` Pen service line (R-D proposal 2026-11-30: Pen service names allow no dot, so
//! the PRD's `goat2.raft` registers as `goat2-raft`). One long-lived byte stream per peer pair
//! carries every call: frames are a 4-byte big-endian length and JSON, and each request has an id
//! so replies can come back in any order. Opening a stream per call would cost a Noise handshake,
//! plus a relay hop without a direct path.
//!
//! The crate stays network-free: the host gives [`StreamTransport`] a [`Dialer`] (goat2-mesh
//! `open_service`) and runs [`serve_line`] on each accepted delivery, after checking the caller
//! is a member of this mesh (the Pen node id goat2-mesh verified).

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::node::ControlTimings;
use crate::transport::{
    ControlTransport, PeerRoles, RaftRequest, RaftResponse, RaftRpc, TransportError,
};
use crate::types::NodeId;

mod gate;
pub use gate::{PeerReport, PeerReportKind};

/// Requests one line answers at once; more wait in the stream.
pub const MAX_IN_FLIGHT: usize = 64;

/// Pen service name of the control line.
pub const SERVICE: &str = "goat2-raft";

/// Largest frame accepted (24 MiB: bounds wire memory now that snapshots stream in 256 KiB chunks
/// and compressed snapshots are capped at 8 MiB).
pub const MAX_FRAME: usize = 24 << 20;

/// One frame: a request (`req`) or the answer to request `id` (`res`). A plain struct: an
/// internally tagged enum would buffer the body, and buffered JSON cannot give openraft's
/// integer-keyed maps (membership) back.
#[derive(Debug, Serialize, Deserialize)]
struct Frame {
    id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    req: Option<RaftRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    res: Option<RaftResponse>,
}

impl Frame {
    fn req(id: u64, req: RaftRequest) -> Self {
        Self {
            id,
            req: Some(req),
            res: None,
        }
    }

    fn res(id: u64, res: RaftResponse) -> Self {
        Self {
            id,
            req: None,
            res: Some(res),
        }
    }
}

#[cfg(test)]
async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, frame: &Frame) -> io::Result<()> {
    write_frame_within(w, frame, DEFAULT_STALL).await
}

/// Writes one frame in pieces, each of which must go out within `stall`: a path that died
/// while a large frame (a snapshot) was going out fails the write instead of blocking the line
/// for good; a slow path that keeps moving is fine.
async fn write_frame_within<W: AsyncWrite + Unpin>(
    w: &mut W,
    frame: &Frame,
    stall: std::time::Duration,
) -> io::Result<()> {
    async fn within(
        stall: std::time::Duration,
        f: impl Future<Output = io::Result<()>>,
    ) -> io::Result<()> {
        tokio::time::timeout(stall, f)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "no write progress"))?
    }
    let body = serde_json::to_vec(frame)?;
    if body.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame too large",
        ));
    }
    within(stall, w.write_all(&(body.len() as u32).to_be_bytes())).await?;
    for piece in body.chunks(64 << 10) {
        within(stall, w.write_all(piece)).await?;
    }
    within(stall, w.flush()).await
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Frame> {
    let len = r.read_u32().await? as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    // Grown as bytes arrive: a declared length alone pins no memory.
    let mut body = Vec::with_capacity(len.min(64 << 10));
    (&mut *r).take(len as u64).read_to_end(&mut body).await?;
    if body.len() != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&body)?)
}

/// Stops the reader task (and so releases its half of the stream) when the line's loop ends or
/// is dropped; a leaked reader would keep the stream open and the peer would never see it close.
struct ReaderGuard(tokio::task::AbortHandle);

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Reads frames on their own task, so a line's loop only waits on cancel-safe channels.
fn spawn_reader<R: AsyncRead + Unpin + Send + 'static>(
    mut rd: R,
) -> (mpsc::Receiver<Frame>, ReaderGuard) {
    let (tx, rx) = mpsc::channel(64);
    let task = tokio::spawn(async move {
        while let Ok(frame) = read_frame(&mut rd).await {
            if tx.send(frame).await.is_err() {
                break;
            }
        }
    });
    (rx, ReaderGuard(task.abort_handle()))
}

/// Opens a byte stream to a peer's `goat2-raft` service.
pub trait Dialer: Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Send + Unpin + 'static;
    fn dial(
        &self,
        target: NodeId,
        addr: &str,
    ) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

/// A dial this machine did not make: no transport, no route, or the peer is not allowed. It says
/// nothing about the peer, so it is no reason to dial it later.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct LocalRefusal(String);

impl LocalRefusal {
    pub fn error(kind: io::ErrorKind, why: impl Into<String>) -> io::Error {
        io::Error::new(kind, Self(why.into()))
    }

    fn is(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|e| e.is::<Self>())
    }
}

type Reply = oneshot::Sender<Result<RaftResponse, TransportError>>;
type Line = mpsc::Sender<(RaftRequest, Reply)>;

/// How long a line may leave a request unanswered without any frame arriving before it is taken
/// for dead (a path that died without a reset: partition, relay drop) and closed, so the next call
/// dials again. Above every round trip (relay RTT up to 1.9 s, PRD home.md) and the relay heartbeat
/// (3 s), so a live line always answers in time; below the 10 s a relay follower waits without a
/// heartbeat before it campaigns, so a dead line is redialled before an election starts. Writes
/// are bounded by it too (each 64 KiB piece), so a write stuck on a dead path ends within it
/// and with it any wait on replies queued behind that write.
pub const DEFAULT_STALL: std::time::Duration = std::time::Duration::from_secs(8);

/// A [`ControlTransport`] over one line per peer, dialled on first use and again after it broke.
/// A dial failure is `Unreachable`; a line that breaks, or stalls (see [`DEFAULT_STALL`]), with
/// calls in flight fails them with `Network`.
pub struct StreamTransport<D: Dialer> {
    dialer: Arc<D>,
    stall: std::time::Duration,
    lines: Mutex<HashMap<NodeId, Arc<tokio::sync::Mutex<Option<Line>>>>>,
    gate: Option<gate::Gate<D>>,
}

impl<D: Dialer> StreamTransport<D> {
    pub fn new(dialer: D) -> Self {
        Self::with_stall(dialer, DEFAULT_STALL)
    }

    pub fn with_stall(dialer: D, stall: std::time::Duration) -> Self {
        Self {
            dialer: Arc::new(dialer),
            stall,
            lines: Mutex::default(),
            gate: None,
        }
    }

    /// A transport that shares one dial per peer between its calls and paces the dials to peers
    /// that do not answer (the rules are in wire/gate.rs). `report` hears of a peer that becomes
    /// unreachable, stays so and recovers. It is called from the failing or answered call and must
    /// not block.
    pub fn gated(
        dialer: D,
        timings: ControlTimings,
        report: impl Fn(PeerReport) + Send + Sync + 'static,
    ) -> Self {
        let mut transport = Self::new(dialer);
        transport.gate = Some(gate::Gate::new(
            transport.dialer.clone(),
            transport.stall,
            timings,
            Box::new(report),
        ));
        transport
    }

    /// Counts a call refused before it reached this transport into the peer's reports.
    pub fn note_refused(&self, target: NodeId, addr: &str, rpc: &RaftRpc, why: &str) {
        if let Some(gate) = &self.gate {
            gate.note_refused(target, addr, rpc, why);
        }
    }

    async fn line(&self, target: NodeId, addr: &str) -> Result<Line, TransportError> {
        // The registry holds independent peer slots; a panic while holding it must not
        // prevent future calls to every peer.
        let slot = self
            .lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(target)
            .or_default()
            .clone();
        // Per peer, so one slow dial holds up only calls to that peer.
        let mut line = slot.lock().await;
        if let Some(tx) = line.as_ref().filter(|tx| !tx.is_closed()) {
            return Ok(tx.clone());
        }
        let stream = self
            .dialer
            .dial(target, addr)
            .await
            .map_err(|e| TransportError::Unreachable(e.to_string()))?;
        let (tx, rx) = mpsc::channel(64);
        tokio::spawn(run_client_line(stream, rx, self.stall, || {}));
        *line = Some(tx.clone());
        Ok(tx)
    }
}

fn closed() -> TransportError {
    TransportError::Network("control line closed".into())
}

impl<D: Dialer> ControlTransport for StreamTransport<D> {
    async fn call(
        &self,
        target: NodeId,
        addr: &str,
        request: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        if let Some(gate) = &self.gate {
            return gate.call(target, addr, request).await;
        }
        let line = self.line(target, addr).await?;
        exchange(line, request).await
    }

    fn set_peers(&self, roles: &PeerRoles) {
        if let Some(gate) = &self.gate {
            gate.set_peers(roles);
        }
    }

    fn retry_now(&self, target: NodeId) {
        if let Some(gate) = &self.gate {
            gate.retry_now(target);
        }
    }
}

async fn exchange(line: Line, request: RaftRequest) -> Result<RaftResponse, TransportError> {
    let (reply, answer) = oneshot::channel();
    line.send((request, reply)).await.map_err(|_| closed())?;
    answer.await.map_err(|_| closed())?
}

/// Carries calls until the stream breaks or the transport lets go of the line. `on_answer` runs
/// for every answer, also a late one. Returns whether the peer answered at all and owed nothing at
/// the end.
async fn run_client_line<S: AsyncRead + AsyncWrite + Send + Unpin + 'static>(
    stream: S,
    mut calls: mpsc::Receiver<(RaftRequest, Reply)>,
    stall: std::time::Duration,
    on_answer: impl Fn(),
) -> bool {
    let mut answered = false;
    let (rd, mut wr) = tokio::io::split(stream);
    let (mut frames, reader) = spawn_reader(rd);
    let mut pending: HashMap<u64, Reply> = HashMap::new();
    let mut next = 0u64;
    // Since when a request has been waiting with nothing heard; a call openraft gave up on still
    // counts (its answer never came).
    let mut unanswered: Option<tokio::time::Instant> = None;
    let mut check = tokio::time::interval(stall / 4);
    // After a long write, check again a period later instead of catching up at once.
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            call = calls.recv() => {
                let Some((req, reply)) = call else { break };
                // Calls openraft gave up on (timed out) never get an answer: drop them here.
                pending.retain(|_, r| !r.is_closed());
                next += 1;
                pending.insert(next, reply);
                let writing = tokio::time::Instant::now();
                if write_frame_within(&mut wr, &Frame::req(next, req), stall).await.is_err() {
                    break;
                }
                // Time spent writing is progress, not silence (a large snapshot over a slow
                // relay): the clock starts once the request is out, and one already running moves
                // on by the write's duration. A new request alone never restarts it, so a dead
                // line with heartbeats still queued does close.
                unanswered = Some(match unanswered {
                    Some(t) => t + writing.elapsed(),
                    None => tokio::time::Instant::now(),
                });
            }
            _ = check.tick() => {
                if unanswered.is_some_and(|t| t.elapsed() >= stall) {
                    break;
                }
            }
            frame = frames.recv() => match frame {
                Some(Frame { id, req: None, res: Some(res) }) => {
                    answered = true;
                    on_answer();
                    if let Some(reply) = pending.remove(&id) {
                        let _ = reply.send(Ok(res));
                    }
                    pending.retain(|_, r| !r.is_closed());
                    unanswered = (!pending.is_empty()).then(tokio::time::Instant::now);
                }
                // A request on a dialled line is a protocol error; the line closes.
                Some(_) | None => break,
            },
        }
    }
    drop(reader);
    // A closed receiver makes the next call dial again.
    calls.close();
    let owes_nothing = unanswered.is_none() && pending.is_empty();
    for (_, reply) in pending {
        let _ = reply.send(Err(closed()));
    }
    answered && owes_nothing
}

/// Answers requests arriving on one accepted line, each on its own task (a slow snapshot install
/// does not hold up heartbeats), until the peer closes it and every answer is written.
/// `handle` is [`crate::ControlNode::handle`] in the host.
pub async fn serve_line<S, H, F>(stream: S, handle: H)
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    H: Fn(RaftRequest) -> F + Send + Sync + 'static,
    F: Future<Output = RaftResponse> + Send + 'static,
{
    let (rd, mut wr) = tokio::io::split(stream);
    let (mut frames, reader) = spawn_reader(rd);
    let (done_tx, mut done) = mpsc::channel::<(u64, Option<RaftResponse>)>(MAX_IN_FLIGHT);
    let (mut reading, mut in_flight) = (true, 0usize);
    while reading || in_flight > 0 {
        tokio::select! {
            // At the cap, frames wait in the stream (back-pressure) until an answer is out.
            frame = frames.recv(), if reading && in_flight < MAX_IN_FLIGHT => match frame {
                Some(Frame { id, req: Some(req), res: None }) => {
                    let (answer, done_tx) = (tokio::spawn(handle(req)), done_tx.clone());
                    in_flight += 1;
                    tokio::spawn(async move {
                        // A handler that panicked frees its place; its caller times out.
                        let _ = done_tx.send((id, answer.await.ok())).await;
                    });
                }
                Some(_) | None => reading = false,
            },
            Some((id, res)) = done.recv() => {
                in_flight -= 1;
                if let Some(res) = res
                    && write_frame_within(&mut wr, &Frame::res(id, res), DEFAULT_STALL)
                        .await
                        .is_err()
                {
                    break;
                }
            }
        }
    }
    drop(reader);
}

/// An accepted stream with the bytes that arrived with its handshake (goat2-mesh
/// `Delivery.rest`) read first, so the host can hand a delivery straight to [`serve_line`].
pub struct Prefixed<S> {
    rest: Vec<u8>,
    read: usize,
    stream: S,
}

impl<S> Prefixed<S> {
    pub fn new(rest: Vec<u8>, stream: S) -> Self {
        Self {
            rest,
            read: 0,
            stream,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        let me = self.get_mut();
        if me.read < me.rest.len() {
            let n = buf.remaining().min(me.rest.len() - me.read);
            buf.put_slice(&me.rest[me.read..me.read + n]);
            me.read += n;
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut me.stream).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        std::pin::Pin::new(&mut self.get_mut().stream).poll_write(cx, data)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().stream).poll_flush(cx)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod gate_tests;
#[cfg(test)]
mod tests;
