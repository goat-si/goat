//! A registration's holder queue: its answers and events written strictly in order, from one task, to the holder's
//! control connection.
//!
//! An answer may be reserved before its text is known (`service.clients` reserves its place in the order before it
//! closes the dropped keys' sessions) and filled later; the writer waits for the head entry to be ready. At most
//! [`HOLDER_QUEUE_CAP`] lines wait: an honest holder sends one op at a time and waits for its answer, so a full
//! queue means a holder that stopped reading, and the queue fails. Once it fails (a write error or deadline, a full
//! queue, the registration ending or being replaced) it is terminal: every waiter is released, the rest is dropped,
//! and the registration's handler writes the queue's last line (the `replaced` notice), half-closes the connection
//! and discards what the holder still sends ([`HOLDER_DRAIN_CAP`] bytes within the drain time) before closing it, so
//! a reset cannot discard lines the holder has not read yet.
//!
//! Owner: lane P2-E (services). Ports `pen/internal/daemon/holder.go` and `discardAndClose`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::io::AsyncReadExt as _;
use tokio::sync::{Notify, watch};

use crate::control::{ConnReader, ConnWriter};
use crate::runtime::StopSignal;

/// Lines that may wait for a holder (`holderQueueCap`).
pub const HOLDER_QUEUE_CAP: usize = 16;
/// Bytes discarded at most once the queue's connection is half-closed (`holderDrainCap`).
pub const HOLDER_DRAIN_CAP: usize = 64 << 10;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct EntryState {
    line: Option<Vec<u8>>,
    /// Final once set: written (true) or dropped (false).
    done: Option<bool>,
}

/// One line for the holder, reserved in the order of the change it reports.
#[derive(Default)]
pub(crate) struct Entry {
    st: Mutex<EntryState>,
    ready: Notify,
    written: Notify,
}

impl Entry {
    /// Sets a reserved entry's line and lets the writer reach it.
    pub fn fill(&self, line: Vec<u8>) {
        lock(&self.st).line = Some(line);
        self.ready.notify_one();
    }

    fn finish(&self, ok: bool) {
        let mut s = lock(&self.st);
        if s.done.is_none() {
            s.done = Some(ok);
        }
        drop(s);
        self.written.notify_one();
    }
}

struct QState {
    entries: VecDeque<Arc<Entry>>,
    failed: bool,
    /// The line to write after the queue failed (`failWith`), taken by [`HolderQueue::close_out`].
    last: Option<Vec<u8>>,
}

struct Out {
    w: ConnWriter,
    /// A write failed, possibly part way through a line: nothing more is written.
    broken: bool,
}

/// The queue.
pub(crate) struct HolderQueue {
    st: Mutex<QState>,
    wake: Notify,
    dead: watch::Sender<bool>,
    out: tokio::sync::Mutex<Option<Out>>,
}

impl HolderQueue {
    pub fn new() -> Arc<Self> {
        Arc::new(HolderQueue {
            st: Mutex::new(QState {
                entries: VecDeque::new(),
                failed: false,
                last: None,
            }),
            wake: Notify::new(),
            dead: watch::channel(false).0,
            out: tokio::sync::Mutex::new(None),
        })
    }

    /// Gives the queue the connection's writer (after the `registered` answer was written on it).
    pub async fn attach(&self, w: ConnWriter) {
        *self.out.lock().await = Some(Out { w, broken: false });
    }

    /// Appends an entry whose line [`Entry::fill`] sets later; none once the queue failed or when it is full (and
    /// then the queue fails).
    pub fn reserve(&self) -> Option<Arc<Entry>> {
        let mut st = lock(&self.st);
        if st.failed {
            return None;
        }
        if st.entries.len() >= HOLDER_QUEUE_CAP {
            drop(st);
            self.fail();
            return None;
        }
        let e = Arc::new(Entry::default());
        st.entries.push_back(Arc::clone(&e));
        drop(st);
        self.wake.notify_one();
        Some(e)
    }

    /// Appends a ready line.
    pub fn push(&self, line: Vec<u8>) -> Option<Arc<Entry>> {
        let e = self.reserve()?;
        e.fill(line);
        Some(e)
    }

    /// Waits until `e` was written (true) or the queue failed before writing it (false).
    pub async fn wait(&self, e: &Entry) -> bool {
        loop {
            let n = e.written.notified();
            if let Some(ok) = lock(&e.st).done {
                return ok;
            }
            n.await;
        }
    }

    /// Whether the queue failed.
    pub fn failed(&self) -> bool {
        lock(&self.st).failed
    }

    /// Resolves once the queue failed.
    pub async fn dead(&self) {
        let mut rx = self.dead.subscribe();
        let _ = rx.wait_for(|d| *d).await;
    }

    /// Writes entries in order until the queue fails.
    pub async fn run(self: Arc<Self>) {
        let mut dead = self.dead.subscribe();
        loop {
            let e = loop {
                {
                    let st = lock(&self.st);
                    if st.failed {
                        return;
                    }
                    if let Some(e) = st.entries.front() {
                        break Arc::clone(e);
                    }
                }
                tokio::select! {
                    () = self.wake.notified() => {}
                    _ = dead.wait_for(|d| *d) => return,
                }
            };
            let line = loop {
                if let Some(l) = lock(&e.st).line.clone() {
                    break l;
                }
                tokio::select! {
                    () = e.ready.notified() => {}
                    _ = dead.wait_for(|d| *d) => return,
                }
            };
            let mut out = self.out.lock().await;
            // checked with write ownership held: once the queue failed, no queued line starts
            let failed = self.failed();
            let ok = match out.as_mut() {
                Some(o) if !failed && !o.broken => {
                    let ok = o.w.write(&line).await.is_ok();
                    o.broken = !ok;
                    ok
                }
                _ => false,
            };
            drop(out);
            {
                let mut st = lock(&self.st);
                if st.entries.front().is_some_and(|f| Arc::ptr_eq(f, &e)) {
                    st.entries.pop_front();
                }
            }
            e.finish(ok);
            if !ok {
                self.fail();
                return;
            }
        }
    }

    /// Makes the queue terminal.
    pub fn fail(&self) {
        self.fail_with(None);
    }

    /// Makes the queue terminal with `last` as the line [`HolderQueue::close_out`] writes after any write in
    /// progress, without waiting on unready entries. Only the first call counts.
    pub fn fail_with(&self, last: Option<Vec<u8>>) {
        let mut st = lock(&self.st);
        if st.failed {
            return;
        }
        st.failed = true;
        st.last = last;
        let dropped: Vec<Arc<Entry>> = st.entries.drain(..).collect();
        drop(st);
        for e in dropped {
            e.finish(false);
        }
        self.dead.send_replace(true);
        self.wake.notify_one();
    }

    /// The end of the connection once the queue failed: the last line (unless a write broke), the half-close, then
    /// a bounded discard of what the holder still sends (`discardAndClose`); the caller then drops the connection.
    pub async fn close_out(&self, reader: &mut ConnReader, drain: Duration, mut stop: StopSignal) {
        let last = lock(&self.st).last.take();
        let mut out = self.out.lock().await;
        if let Some(o) = out.as_mut() {
            if let Some(l) = last
                && !o.broken
            {
                let _ = o.w.write(&l).await;
            }
            let _ = o.w.close_write().await;
        }
        drop(out);
        let discard = async {
            let mut buf = [0u8; 4096];
            let mut n = 0;
            while n < HOLDER_DRAIN_CAP {
                match reader.inner().read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(k) => n += k,
                }
            }
        };
        tokio::select! {
            _ = tokio::time::timeout(drain, discard) => {}
            _ = stop.stopped() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::ControlConn;

    #[tokio::test]
    async fn a_full_queue_fails_and_releases_every_waiter() {
        let q = HolderQueue::new();
        let held: Vec<_> = (0..HOLDER_QUEUE_CAP)
            .map(|_| q.reserve().unwrap())
            .collect();
        assert!(q.reserve().is_none(), "the 17th line fails the queue");
        assert!(q.failed());
        for e in &held {
            assert!(!q.wait(e).await, "dropped, never written");
        }
        assert!(q.push(b"late\n".to_vec()).is_none(), "terminal");
    }

    #[tokio::test]
    async fn lines_go_out_in_reservation_order_and_the_last_line_closes() {
        let (ours, mut theirs) = tokio::io::duplex(4096);
        let slot = Arc::new(tokio::sync::Semaphore::new(1))
            .try_acquire_owned()
            .unwrap();
        let parts = ControlConn::new(Box::new(ours), slot, Duration::from_secs(5)).into_parts();
        let (mut reader, writer) = (parts.reader, parts.writer);
        let q = HolderQueue::new();
        q.attach(writer).await;
        tokio::spawn(Arc::clone(&q).run());
        let first = q.reserve().unwrap();
        let second = q.push(b"two\n".to_vec()).unwrap();
        first.fill(b"one\n".to_vec());
        assert!(q.wait(&second).await);
        q.fail_with(Some(b"last\n".to_vec()));
        let stop = crate::runtime::Bus::default().stop_signal();
        q.close_out(&mut reader, Duration::from_millis(50), stop)
            .await;
        let mut got = Vec::new();
        theirs.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"one\ntwo\nlast\n");
    }
}
