//! Stream splice with credit between a session's stream records and a local socket.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/stream/stream.go` (the record framing itself is `goat2_pen_proto::stream`).
//!
//! Records follow Go's reader exactly: a DATA record carries any number of bytes after its type (Go never refuses a
//! long one here; the Noise record bounds it), FIN is one byte, CREDIT five. Every protocol error closes 4400, DATA past
//! the window 4408.
//!
//! Outbound frames use two strictly separated paths pumped by a single `outbound_pump`:
//! - A bounded outbound DATA/FIN queue (`OUTBOUND_DATA_QUEUE_CAP`).
//! - A dedicated high-priority CREDIT accumulator + non-blocking wakeup signal that is always drained
//!   strictly ahead of queued DATA/FIN frames so stalled senders never starve behind outbound data backpressure.
//! - Sub-threshold consumed credit flushes after [`STREAM_CREDIT_IDLE_FLUSH`] (`1s`) of receive-side idle.

use crate::clock::{Cancel, SharedClock, system_clock};
use crate::conn::{Link, LinkError, close_code};
use crate::limits::{
    STREAM_CREDIT_EVERY, STREAM_CREDIT_IDLE_FLUSH, STREAM_MAX_DATA, STREAM_WINDOW,
};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc};

pub use goat2_pen_proto::stream::{TYPE_CREDIT, TYPE_DATA, TYPE_FIN};

const OUTBOUND_DATA_QUEUE_CAP: usize = 4;

/// How a splice failed. `delivered` is Go's `stream.Delivered`: the peer's whole stream, up to its FIN, had reached
/// the writer, so only the other direction was cut.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{err}")]
pub struct SpliceError {
    /// What ended the splice.
    pub err: LinkError,
    /// Whether the peer's data had all been written out.
    pub delivered: bool,
}

fn protocol() -> LinkError {
    LinkError::closed(close_code::CRYPTO)
}

struct State {
    failed: Option<LinkError>,
    inflight: usize,
    pending: usize,
    credit_queued: usize,
    credits_done: bool,
    queue: VecDeque<Vec<u8>>,
    peer_fin: bool,
    sent_fin: bool,
    writing: bool,
    stop_reader: bool,
}

struct Shared<'a> {
    link: &'a dyn Link,
    clock: SharedClock,
    st: Mutex<State>,
    changed: Notify,
    failed_cancel: Cancel,
    credit_wake_tx: mpsc::Sender<()>,
    writer_wake_tx: mpsc::Sender<()>,
}

impl Shared<'_> {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn wake_pump(&self) {
        let _ = self.credit_wake_tx.try_send(());
    }

    fn wake_writer(&self) {
        let _ = self.writer_wake_tx.try_send(());
    }

    fn fail(&self, err: LinkError) {
        {
            let mut st = self.lock();
            if st.failed.is_none() {
                st.failed = Some(err);
            }
        }
        self.failed_cancel.cancel();
        self.changed.notify_waiters();
        self.wake_writer();
        self.wake_pump();
    }

    fn delivered(&self) -> bool {
        let st = self.lock();
        st.peer_fin && st.queue.is_empty() && !st.writing
    }

    fn enqueue_credit(&self, n: usize) {
        if n == 0 {
            return;
        }
        self.lock().credit_queued += n;
        self.wake_pump();
    }

    fn finish_credits(&self) {
        self.lock().credits_done = true;
        self.wake_pump();
    }

    /// Atomically claims queued priority credit and decrements `pending` right before `link.send(TYPE_CREDIT)`.
    fn take_queued_credit(&self) -> (usize, bool, bool) {
        let mut st = self.lock();
        if st.failed.is_some() {
            return (0, true, true);
        }
        let c = st.credit_queued;
        if c > 0 {
            st.credit_queued = 0;
            st.pending = st.pending.saturating_sub(c);
        }
        (c, st.credits_done, false)
    }

    async fn send_credit_frame(&self, n: usize) {
        let mut rec = [TYPE_CREDIT, 0, 0, 0, 0];
        rec[1..].copy_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
        // Best effort: a dead link surfaces in the reader.
        let _ = self.link.send(&rec).await;
    }

    /// Waits until `ready` holds on the state, then runs `then` under the same lock.
    async fn wait<T>(
        &self,
        ready: impl Fn(&State) -> bool,
        then: impl FnOnce(&mut State) -> T,
    ) -> T {
        let mut then = Some(then);
        loop {
            let n = self.changed.notified();
            {
                let mut st = self.lock();
                if ready(&st) {
                    let f = then
                        .take()
                        .unwrap_or_else(|| unreachable!("wait runs its continuation once"));
                    return f(&mut st);
                }
            }
            n.await;
        }
    }

    /// Sole caller of `link.send`. Drains priority CREDIT updates strictly ahead of queued DATA/FIN frames.
    async fn outbound_pump(
        &self,
        data_rx: mpsc::Receiver<Vec<u8>>,
        mut credit_wake_rx: mpsc::Receiver<()>,
    ) -> Result<(), LinkError> {
        let mut data_rx = Some(data_rx);
        loop {
            let (c, credits_done, failed) = self.take_queued_credit();
            if failed {
                return Ok(());
            }
            if c > 0 {
                self.send_credit_frame(c).await;
                continue;
            }
            if data_rx.is_none() && credits_done {
                return Ok(());
            }

            let next_data = tokio::select! {
                biased;
                () = self.failed_cancel.cancelled() => return Ok(()),
                _ = credit_wake_rx.recv() => continue,
                opt = async {
                    match data_rx.as_mut() {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => opt,
            };

            let Some(frame) = next_data else {
                data_rx = None;
                continue;
            };

            // Drain any priority CREDIT that arrived while waiting before emitting this DATA/FIN frame.
            let (c, _, failed) = self.take_queued_credit();
            if failed {
                return Ok(());
            }
            if c > 0 {
                self.send_credit_frame(c).await;
            }

            if frame.len() == 1 && frame[0] == TYPE_FIN {
                self.lock().sent_fin = true;
                self.link.send(&frame).await?;
                let both = {
                    let mut st = self.lock();
                    if st.peer_fin {
                        st.stop_reader = true;
                        true
                    } else {
                        false
                    }
                };
                if both {
                    self.changed.notify_waiters();
                }
                continue;
            }
            self.link.send(&frame).await?;
        }
    }

    async fn sender<R: AsyncRead + Unpin>(
        &self,
        mut r: R,
        data_tx: mpsc::Sender<Vec<u8>>,
    ) -> Result<(), LinkError> {
        let mut buf = vec![0u8; STREAM_MAX_DATA];
        loop {
            let read = r.read(&mut buf).await;
            let n = match read {
                Ok(n) => n,
                Err(e) => {
                    if self.lock().failed.is_some() {
                        return Ok(());
                    }
                    return Err(LinkError::Failed(e.to_string()));
                }
            };
            if n == 0 {
                tokio::select! {
                    biased;
                    () = self.failed_cancel.cancelled() => {}
                    _ = data_tx.send(vec![TYPE_FIN]) => {}
                }
                return Ok(());
            }
            let failed = self
                .wait(
                    |st| st.inflight + n <= STREAM_WINDOW || st.failed.is_some(),
                    |st| {
                        if st.failed.is_none() {
                            st.inflight += n;
                        }
                        st.failed.is_some()
                    },
                )
                .await;
            if failed {
                return Ok(());
            }
            let mut frame = Vec::with_capacity(1 + n);
            frame.push(TYPE_DATA);
            frame.extend_from_slice(&buf[..n]);
            tokio::select! {
                biased;
                () = self.failed_cancel.cancelled() => return Ok(()),
                res = data_tx.send(frame) => {
                    if res.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Dispatches records: DATA to the writer's queue, CREDIT to the sender, until both sides sent FIN.
    async fn reader(&self) -> Result<(), LinkError> {
        loop {
            let stop = self.wait(|st| st.stop_reader, |_| ());
            let rec = tokio::select! {
                r = self.link.recv() => r,
                () = stop => return Ok(()),
            };
            let rec = match rec {
                Ok(r) => r,
                Err(e) => {
                    let st = self.lock();
                    if st.peer_fin && st.sent_fin {
                        return Ok(());
                    }
                    return Err(e);
                }
            };
            let Some((&tag, rest)) = rec.split_first() else {
                return Err(protocol());
            };
            match tag {
                TYPE_DATA => {
                    let has_bytes = {
                        let mut st = self.lock();
                        if st.peer_fin {
                            return Err(protocol());
                        }
                        st.pending += rest.len();
                        if st.pending > STREAM_WINDOW {
                            return Err(LinkError::closed(close_code::TIMEOUT));
                        }
                        if !rest.is_empty() {
                            st.queue.push_back(rest.to_vec());
                            true
                        } else {
                            false
                        }
                    };
                    if has_bytes {
                        self.wake_writer();
                    }
                }
                TYPE_FIN => {
                    if !rest.is_empty() {
                        return Err(protocol());
                    }
                    let done = {
                        let mut st = self.lock();
                        if st.peer_fin {
                            return Err(protocol());
                        }
                        st.peer_fin = true;
                        st.sent_fin
                    };
                    self.wake_writer();
                    if done {
                        return Ok(());
                    }
                }
                TYPE_CREDIT => {
                    let Ok(b) = <[u8; 4]>::try_from(rest) else {
                        return Err(protocol());
                    };
                    let c = u32::from_le_bytes(b) as usize;
                    {
                        let mut st = self.lock();
                        if c > st.inflight {
                            return Err(protocol());
                        }
                        st.inflight -= c;
                    }
                    self.changed.notify_waiters();
                }
                _ => return Err(protocol()),
            }
        }
    }

    /// Drains received DATA into `w` and credits what it consumed (at `STREAM_CREDIT_EVERY`,
    /// after `STREAM_CREDIT_IDLE_FLUSH` of receive-side idle, or on peer FIN).
    async fn writer<W: AsyncWrite + Unpin>(
        &self,
        mut w: W,
        half_close: bool,
        mut writer_wake_rx: mpsc::Receiver<()>,
    ) -> Result<(), LinkError> {
        let mut consumed = 0usize;
        let mut idle_sleep: Option<BoxFuture<'static, ()>> = None;
        loop {
            let next = {
                let mut st = self.lock();
                if st.failed.is_some() {
                    st.credits_done = true;
                    drop(st);
                    self.wake_pump();
                    return Ok(());
                }
                if let Some(p) = st.queue.pop_front() {
                    st.writing = true;
                    Some(Some(p))
                } else if st.peer_fin {
                    Some(None)
                } else {
                    None
                }
            };
            match next {
                Some(Some(p)) => {
                    idle_sleep = None;
                    if let Err(e) = w.write_all(&p).await {
                        self.finish_credits();
                        return Err(LinkError::Failed(e.to_string()));
                    }
                    self.lock().writing = false;
                    consumed += p.len();
                    if consumed >= STREAM_CREDIT_EVERY {
                        self.enqueue_credit(consumed);
                        consumed = 0;
                    }
                }
                Some(None) => break,
                None => {
                    if consumed > 0 && idle_sleep.is_none() {
                        idle_sleep = Some(self.clock.sleep(STREAM_CREDIT_IDLE_FLUSH));
                    }
                    tokio::select! {
                        biased;
                        () = self.failed_cancel.cancelled() => {
                            self.finish_credits();
                            return Ok(());
                        }
                        () = async {
                            match idle_sleep.as_mut() {
                                Some(f) => f.await,
                                None => std::future::pending().await,
                            }
                        } => {
                            idle_sleep = None;
                            if consumed > 0 {
                                self.enqueue_credit(consumed);
                                consumed = 0;
                            }
                        }
                        _ = writer_wake_rx.recv() => {}
                    }
                }
            }
        }
        drop(idle_sleep);
        if consumed > 0 {
            self.enqueue_credit(consumed);
        }
        self.finish_credits();
        if half_close {
            w.shutdown()
                .await
                .map_err(|e| LinkError::Failed(e.to_string()))?;
        } else {
            w.flush()
                .await
                .map_err(|e| LinkError::Failed(e.to_string()))?;
        }
        Ok(())
    }
}

/// Copies `r` into the session and the session into `w` (Go `stream.Splice`). Ends cleanly when both sides sent FIN
/// and the peer's data reached `w`; `half_close` shuts `w` down at the peer's FIN. On error it closes the link (with
/// the error's code, 4404 when it has none) and returns at once; the caller closes `r` and `w`.
pub async fn splice<R, W>(link: &dyn Link, r: R, w: W, half_close: bool) -> Result<(), SpliceError>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    splice_with_clock(link, r, w, half_close, system_clock()).await
}

/// [`splice`] with an injected [`SharedClock`] for deterministic idle-credit timing tests.
pub async fn splice_with_clock<R, W>(
    link: &dyn Link,
    r: R,
    w: W,
    half_close: bool,
    clock: SharedClock,
) -> Result<(), SpliceError>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    let (data_tx, data_rx) = mpsc::channel(OUTBOUND_DATA_QUEUE_CAP);
    let (credit_wake_tx, credit_wake_rx) = mpsc::channel(1);
    let (writer_wake_tx, writer_wake_rx) = mpsc::channel(1);
    let s = Shared {
        link,
        clock,
        st: Mutex::new(State {
            failed: None,
            inflight: 0,
            pending: 0,
            credit_queued: 0,
            credits_done: false,
            queue: VecDeque::new(),
            peer_fin: false,
            sent_fin: false,
            writing: false,
            stop_reader: false,
        }),
        changed: Notify::new(),
        failed_cancel: Cancel::new(),
        credit_wake_tx,
        writer_wake_tx,
    };
    let mut tasks: FuturesUnordered<BoxFuture<'_, Result<(), LinkError>>> = FuturesUnordered::new();
    tasks.push(Box::pin(s.sender(r, data_tx)));
    tasks.push(Box::pin(s.writer(w, half_close, writer_wake_rx)));
    tasks.push(Box::pin(s.reader()));
    tasks.push(Box::pin(s.outbound_pump(data_rx, credit_wake_rx)));
    while let Some(res) = tasks.next().await {
        if let Err(err) = res {
            s.fail(err.clone());
            drop(tasks);
            let code = match err.code() {
                0 => close_code::OFFLINE,
                c => c,
            };
            link.close(code).await;
            return Err(SpliceError {
                delivered: s.delivered(),
                err,
            });
        }
    }
    link.close(close_code::NORMAL).await;
    Ok(())
}
