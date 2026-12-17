//! Stream splice with credit between a session's stream records and a local socket.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/stream/stream.go` (the record framing itself is `goat2_pen_proto::stream`).
//!
//! Records follow Go's reader exactly: a DATA record carries any number of bytes after its type (Go never refuses a
//! long one here; the Noise record bounds it), FIN is one byte, CREDIT five. Every protocol error closes 4400, DATA past
//! the window 4408.

use crate::conn::{Link, LinkError, close_code};
use crate::limits::{STREAM_CREDIT_EVERY, STREAM_MAX_DATA, STREAM_WINDOW};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Notify;

pub use goat2_pen_proto::stream::{TYPE_CREDIT, TYPE_DATA, TYPE_FIN};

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
    queue: VecDeque<Vec<u8>>,
    peer_fin: bool,
    sent_fin: bool,
    writing: bool,
    stop_reader: bool,
}

struct Shared<'a> {
    link: &'a dyn Link,
    st: Mutex<State>,
    changed: Notify,
}

impl Shared<'_> {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn fail(&self, err: LinkError) {
        {
            let mut st = self.lock();
            if st.failed.is_none() {
                st.failed = Some(err);
            }
        }
        self.changed.notify_waiters();
    }

    fn delivered(&self) -> bool {
        let st = self.lock();
        st.peer_fin && st.queue.is_empty() && !st.writing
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

    async fn sender<R: AsyncRead + Unpin>(&self, mut r: R) -> Result<(), LinkError> {
        let mut chunk = vec![0u8; 1 + STREAM_MAX_DATA];
        loop {
            let read = r.read(&mut chunk[1..]).await;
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
                let both = {
                    let mut st = self.lock();
                    st.sent_fin = true;
                    st.peer_fin
                };
                self.link.send(&[TYPE_FIN]).await?;
                if both {
                    self.lock().stop_reader = true;
                    self.changed.notify_waiters();
                }
                return Ok(());
            }
            let failed = self
                .wait(
                    |st| st.inflight + n <= STREAM_WINDOW || st.failed.is_some(),
                    |st| {
                        st.inflight += n;
                        st.failed.is_some()
                    },
                )
                .await;
            if failed {
                return Ok(());
            }
            chunk[0] = TYPE_DATA;
            self.link.send(&chunk[..=n]).await?;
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
                    {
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
                        }
                    }
                    self.changed.notify_waiters();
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
                    self.changed.notify_waiters();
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

    async fn send_credit(&self, n: usize) -> Result<(), LinkError> {
        self.lock().pending -= n;
        let mut rec = [TYPE_CREDIT, 0, 0, 0, 0];
        rec[1..].copy_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
        self.link.send(&rec).await
    }

    /// Drains received DATA into `w` and credits what it consumed.
    async fn writer<W: AsyncWrite + Unpin>(
        &self,
        mut w: W,
        half_close: bool,
    ) -> Result<(), LinkError> {
        let mut consumed = 0usize;
        loop {
            let next = self
                .wait(
                    |st| !st.queue.is_empty() || st.peer_fin || st.failed.is_some(),
                    |st| {
                        if st.failed.is_some() {
                            return Err(());
                        }
                        let p = st.queue.pop_front();
                        if p.is_some() {
                            st.writing = true;
                        }
                        Ok(p)
                    },
                )
                .await;
            let p = match next {
                Err(()) => return Ok(()),
                Ok(None) => break,
                Ok(Some(p)) => p,
            };
            w.write_all(&p)
                .await
                .map_err(|e| LinkError::Failed(e.to_string()))?;
            self.lock().writing = false;
            consumed += p.len();
            if consumed >= STREAM_CREDIT_EVERY {
                // Best effort: a dead link surfaces in the reader.
                let _ = self.send_credit(consumed).await;
                consumed = 0;
            }
        }
        if consumed > 0 {
            let _ = self.send_credit(consumed).await;
        }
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
    let s = Shared {
        link,
        st: Mutex::new(State {
            failed: None,
            inflight: 0,
            pending: 0,
            queue: VecDeque::new(),
            peer_fin: false,
            sent_fin: false,
            writing: false,
            stop_reader: false,
        }),
        changed: Notify::new(),
    };
    let mut tasks: FuturesUnordered<BoxFuture<'_, Result<(), LinkError>>> = FuturesUnordered::new();
    tasks.push(Box::pin(s.sender(r)));
    tasks.push(Box::pin(s.writer(w, half_close)));
    tasks.push(Box::pin(s.reader()));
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
