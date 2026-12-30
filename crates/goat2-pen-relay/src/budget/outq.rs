//! One ordered writer per socket keeps slow peers off the room lock (`outq.go:192-711`). Charge [`Budget`]
//! before copying session data through write completion. Windows, pong limits and the queue cap bound control
//! traffic. Exceeding the window plus slack aborts the socket.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_pen_proto::wire;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use super::pool::{Budget, alloc_size, go_cap};
use crate::accounting::SessionTally;
use crate::contract::{MAX_QUEUED_PONGS, QUEUE_SLACK, RELAY_HEADROOM, SOCKET_WINDOW};

/// `itemOverhead` covers ring storage at worst-case quarter occupancy.
pub const ITEM_OVERHEAD: usize = 128;
/// Limit OPEN and CLOSE frames to about 960 sessions so churn cannot consume the entire uplink window.
pub const SESSION_FRAME_ROOM: usize = 256 << 10;
/// What one OPEN or CLOSE frame costs in a queue (`sessionFrameCost`).
pub const SESSION_FRAME_COST: usize = ITEM_OVERHEAD + alloc_size(wire::HEADER_LEN + 2);
/// Wait up to coder/websocket's five seconds for the peer's close.
pub const CLOSE_HANDSHAKE_WAIT: Duration = Duration::from_secs(5);

/// A socket's abort (Go's `CloseNow`): drops the connection at once; every task serving the socket stops.
#[derive(Debug, Default)]
pub struct Abort {
    fired: AtomicBool,
    notify: Notify,
}

impl Abort {
    pub fn new() -> Arc<Self> {
        Arc::new(Abort::default())
    }

    pub fn abort(&self) {
        if !self.fired.swap(true, Ordering::SeqCst) {
            self.notify.notify_waiters();
        }
    }

    pub fn is_aborted(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }

    /// Resolves once the socket is aborted.
    pub async fn aborted(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_aborted() {
                return;
            }
            notified.await;
        }
    }
}

/// A boxed future the writer awaits.
pub type WriteFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The part of a WebSocket the queue writes to (Go's `wsWriter`). Aborting goes through the socket's [`Abort`].
pub trait WsWriter: Send + 'static {
    /// One message; it fails when the connection does.
    fn write(&mut self, text: bool, data: Box<[u8]>) -> WriteFuture<'_, io::Result<()>>;
    /// The close handshake with `code` and no reason (Go's `Conn.Close`); it ends the connection.
    fn close(&mut self, code: u16) -> WriteFuture<'_, ()>;
}

/// Item flags (`itemText` ...).
const ITEM_TEXT: u8 = 1;
const ITEM_PONG: u8 = 1 << 1;
const ITEM_CHARGED: u8 = 1 << 2;
const ITEM_SESSION: u8 = 1 << 3;
const ITEM_TUNNEL: u8 = 1 << 4;
const ITEM_MARK: u8 = 1 << 5;
const ITEM_WEBHOOK: u8 = 1 << 6;

/// Keep four ring slots within `itemOverhead` for quarter-full rings.
#[derive(Debug)]
struct OutItem {
    data: Box<[u8]>,
    /// The client session a DATA frame on an uplink belongs to, else 0.
    sid: u32,
    close: u16,
    flags: u8,
}

impl OutItem {
    fn new(data: Box<[u8]>, sid: u32, flags: u8) -> Self {
        OutItem {
            data,
            sid,
            close: 0,
            flags,
        }
    }

    fn close(code: u16) -> Self {
        OutItem {
            data: Box::default(),
            sid: 0,
            close: code,
            flags: 0,
        }
    }

    fn mark(sid: u32) -> Self {
        OutItem {
            data: Box::default(),
            sid,
            close: 0,
            flags: ITEM_MARK,
        }
    }

    fn is(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// What it costs (`cost`): Go's buffer for its data (`cap(it.data)`) and its slot.
    fn cost(&self) -> usize {
        go_cap(self.data.len()) + ITEM_OVERHEAD
    }
}

/// The ring's smallest size (`minRing`).
const MIN_RING: usize = 8;

#[derive(Default)]
struct State {
    ring: VecDeque<OutItem>,
    /// What the queued items cost, the one being written excluded.
    bytes: usize,
    /// What of `bytes` the budget carries; `writing` and `writing_charged` are the same for the item being written.
    charged: usize,
    writing: usize,
    writing_charged: usize,
    /// One pending webhook per room is exempt from session shares and the hard cap.
    webhook: usize,
    writing_webhook: usize,
    /// Reserved and queued session frames together cannot exceed [`SESSION_FRAME_ROOM`].
    reserved: usize,
    session_bytes: usize,
    by_sid: HashMap<u32, usize>,
    pongs: usize,
    done: bool,
    writer_done: bool,
    close_timer: Option<JoinHandle<()>>,
    own: Option<Arc<SessionTally>>,
    tallies: HashMap<u32, Arc<SessionTally>>,
    writing_tally: Option<Arc<SessionTally>>,
}

/// A socket's outbound queue.
pub struct OutQueue {
    state: Mutex<State>,
    budget: Option<Budget>,
    abort: Arc<Abort>,
    timeout: Duration,
    wake: Notify,
    ended: watch::Sender<bool>,
    on_write_fail: Option<Box<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for OutQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutQueue").finish_non_exhaustive()
    }
}

impl OutQueue {
    /// Charge session data to `budget`. Write failures and timeouts trigger `on_write_fail`.
    pub fn start(
        ws: Box<dyn WsWriter>,
        abort: Arc<Abort>,
        timeout: Duration,
        budget: Option<Budget>,
        on_write_fail: Option<Box<dyn Fn() + Send + Sync>>,
    ) -> Arc<OutQueue> {
        let (ended, _) = watch::channel(false);
        let q = Arc::new(OutQueue {
            state: Mutex::new(State::default()),
            budget,
            abort,
            timeout,
            wake: Notify::new(),
            ended,
            on_write_fail,
        });
        tokio::spawn(Arc::clone(&q).run(ws));
        q
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn try_charge(&self, n: usize) -> bool {
        self.budget.as_ref().is_none_or(|b| b.try_queue(n))
    }

    fn release(&self, n: usize) {
        if let Some(b) = &self.budget {
            b.release(n);
        }
    }

    /// Charge before building DATA and run `before_push` after charging but before the writer sees it.
    pub fn offer_frame_with(&self, sid: u32, payload: &[u8], before_push: impl FnOnce()) -> bool {
        let n = wire::HEADER_LEN + payload.len();
        self.offer_built(
            n,
            sid,
            ITEM_CHARGED,
            |buf| {
                buf.push(wire::FRAME_DATA);
                buf.extend_from_slice(&sid.to_le_bytes());
                buf.extend_from_slice(payload);
            },
            before_push,
        )
    }

    /// Tunnel DATA uses `client_sid` on the wire and `room_sid` for accounting and tallies.
    pub fn offer_tunnel_frame_with(
        &self,
        client_sid: u32,
        room_sid: u32,
        payload: &[u8],
        before_push: impl FnOnce(),
    ) -> bool {
        let n = wire::HEADER_LEN + payload.len();
        self.offer_built(
            n,
            room_sid,
            ITEM_CHARGED | ITEM_TUNNEL,
            |buf| {
                buf.push(wire::FRAME_DATA);
                buf.extend_from_slice(&client_sid.to_le_bytes());
                buf.extend_from_slice(payload);
            },
            before_push,
        )
    }

    /// Queues a copy of a session's data (`offerWith`), charged before the copy is made.
    pub fn offer_with(&self, data: &[u8], sid: u32, before_push: impl FnOnce()) -> bool {
        self.offer_built(
            data.len(),
            sid,
            ITEM_CHARGED,
            |buf| buf.extend_from_slice(data),
            before_push,
        )
    }

    fn offer_built(
        &self,
        n: usize,
        sid: u32,
        flags: u8,
        fill: impl FnOnce(&mut Vec<u8>),
        before_push: impl FnOnce(),
    ) -> bool {
        let mut reserved = ITEM_OVERHEAD;
        if n > 0 {
            reserved += alloc_size(n);
        }
        if !self.try_charge(reserved) {
            return false;
        }
        let mut buf = Vec::with_capacity(n);
        fill(&mut buf);
        let it = OutItem::new(buf.into_boxed_slice(), sid, flags);
        let cost = it.cost();
        if cost > reserved {
            if !self.try_charge(cost - reserved) {
                self.release(reserved);
                return false;
            }
        } else if cost < reserved {
            self.release(reserved - cost);
        }
        before_push();
        self.push(it);
        true
    }

    /// A binary control message (the challenge).
    pub fn binary(&self, b: &[u8]) {
        self.push(OutItem::new(b.into(), 0, 0));
    }

    /// A text control message; a pong past [`MAX_QUEUED_PONGS`] waiting is dropped.
    pub fn text(&self, s: &str) {
        let mut flags = ITEM_TEXT;
        if s == "pong" {
            flags |= ITEM_PONG;
        }
        self.push(OutItem::new(s.as_bytes().into(), 0, flags));
    }

    /// Queues one webhook frame, charged to the budget. False when the budget has no room for it.
    pub fn offer_webhook(&self, frame: Box<[u8]>) -> bool {
        let it = OutItem::new(frame, 0, ITEM_CHARGED | ITEM_WEBHOOK);
        if !self.try_charge(it.cost()) {
            return false;
        }
        self.push(it);
        true
    }

    fn push(&self, it: OutItem) {
        let c = it.cost();
        let mut st = self.lock();
        if st.done || (it.is(ITEM_PONG) && st.pongs >= MAX_QUEUED_PONGS) {
            drop(st);
            if it.is(ITEM_CHARGED) {
                self.release(c);
            }
            return;
        }
        if it.close != 0 {
            st.done = true;
        } else if !it.is(ITEM_WEBHOOK)
            && st.bytes + st.writing - st.webhook + c > SOCKET_WINDOW + RELAY_HEADROOM + QUEUE_SLACK
        {
            if it.is(ITEM_CHARGED) {
                self.release(c);
            }
            let released = self.drop_locked(&mut st);
            drop(st);
            release_tallies(released);
            self.abort.abort();
            self.wake.notify_one();
            return;
        }
        st.bytes += c;
        if it.is(ITEM_CHARGED) {
            st.charged += c;
        }
        if it.is(ITEM_WEBHOOK) {
            st.webhook += c;
        }
        if it.sid != 0 {
            *st.by_sid.entry(it.sid).or_default() += c;
        }
        if it.is(ITEM_PONG) {
            st.pongs += 1;
        }
        st.ring.push_back(it);
        drop(st);
        self.wake.notify_one();
    }

    /// Sets the tally a client's queue counts its delivered session data toward (`setOwn`).
    pub fn set_own(&self, tally: Arc<SessionTally>) {
        self.lock().own = Some(tally);
    }

    /// Retain `tally` through the session end mark. Return false for a closed queue or duplicate `sid`.
    pub fn track(&self, sid: u32, tally: Arc<SessionTally>) -> bool {
        let mut st = self.lock();
        if st.done || st.tallies.contains_key(&sid) {
            return false;
        }
        tally.retain();
        st.tallies.insert(sid, tally);
        true
    }

    /// Queues `sid`'s end mark behind its frames (`endSession`).
    pub fn end_session(&self, sid: u32) {
        let mut st = self.lock();
        if !st.tallies.contains_key(&sid) {
            return;
        }
        st.ring.push_back(OutItem::mark(sid));
        drop(st);
        self.wake.notify_one();
    }

    /// Refund charges and reservations. Release the returned tallies outside the queue lock.
    fn drop_locked(&self, st: &mut State) -> Vec<Arc<SessionTally>> {
        st.done = true;
        self.release(st.charged + st.reserved);
        st.bytes = 0;
        st.webhook = st.writing_webhook;
        st.charged = 0;
        st.reserved = 0;
        st.session_bytes = 0;
        st.ring = VecDeque::new();
        st.by_sid = HashMap::new();
        st.tallies.drain().map(|(_, t)| t).collect()
    }

    /// What the queue holds for one session and in total, overhead included (`queued`).
    pub fn queued(&self, sid: u32) -> (usize, usize) {
        let st = self.lock();
        (
            st.by_sid.get(&sid).copied().unwrap_or(0),
            st.bytes + st.writing - st.webhook + st.reserved,
        )
    }

    /// Reserve session frame bytes against both window and budget or return false without charging.
    pub fn reserve(&self, n: usize) -> bool {
        let mut st = self.lock();
        if st.done
            || st.session_bytes + n > SESSION_FRAME_ROOM
            || st.bytes + st.writing - st.webhook + st.reserved + n > SOCKET_WINDOW
        {
            return false;
        }
        if !self.try_charge(n) {
            return false;
        }
        st.reserved += n;
        st.session_bytes += n;
        true
    }

    /// Gives back `n` bytes [`OutQueue::reserve`] set aside that will not be used (`unreserve`).
    pub fn unreserve(&self, n: usize) {
        let mut st = self.lock();
        if st.done {
            return;
        }
        st.reserved -= n;
        st.session_bytes -= n;
        self.release(n);
    }

    /// Queues `b` on `n` bytes [`OutQueue::reserve`] set aside (`pushReserved`).
    pub fn push_reserved(&self, b: &[u8], n: usize) {
        let it = OutItem::new(b.into(), 0, ITEM_CHARGED | ITEM_SESSION);
        {
            let mut st = self.lock();
            if st.done {
                // drop_locked gave the reservation back.
                return;
            }
            st.reserved -= n;
        }
        let cost = it.cost();
        if cost < n {
            self.release(n - cost);
        } else if cost > n {
            // Never: a session frame's buffer is 8 bytes. Charged anyway rather than held uncounted.
            self.try_charge(cost - n);
        }
        self.push(it);
    }

    /// Queues the close; a writer still busy after the write timeout is aborted (`close`).
    pub fn close(&self, code: u16) {
        self.push(OutItem::close(code));
        self.arm_close_timer();
    }

    fn arm_close_timer(&self) {
        let mut ended = self.ended.subscribe();
        let abort = Arc::clone(&self.abort);
        let timeout = self.timeout;
        let timer = tokio::spawn(async move {
            if tokio::time::timeout(timeout, ended.wait_for(|e| *e))
                .await
                .is_err()
            {
                abort.abort();
            }
        });
        // The timer holds the socket's abort: it goes once the writer has ended.
        let mut st = self.lock();
        if st.writer_done {
            drop(st);
            timer.abort();
        } else if let Some(old) = st.close_timer.replace(timer) {
            old.abort();
        }
    }

    /// Resolves once the writer has ended (`wait`).
    pub async fn wait(&self) {
        let mut ended = self.ended.subscribe();
        let _ = ended.wait_for(|e| *e).await;
    }

    /// Whether the writer has ended.
    pub fn ended(&self) -> bool {
        *self.ended.borrow()
    }

    fn write_failed(&self) {
        if let Some(f) = &self.on_write_fail {
            f();
        }
    }

    /// Takes the oldest item, still charged: the writer gives its cost back once written (`pop`).
    fn pop(st: &mut State) -> Option<OutItem> {
        let it = st.ring.pop_front()?;
        if it.is(ITEM_MARK) {
            return Some(it);
        }
        st.writing_tally = None;
        if it.is(ITEM_CHARGED) && !it.is(ITEM_SESSION) {
            let t = if it.sid != 0 {
                st.tallies.get(&it.sid).cloned()
            } else {
                st.own.clone()
            };
            if let Some(t) = t {
                t.retain();
                st.writing_tally = Some(t);
            }
        }
        let c = it.cost();
        st.bytes -= c;
        st.writing = c;
        st.writing_webhook = if it.is(ITEM_WEBHOOK) { c } else { 0 };
        st.writing_charged = 0;
        if it.is(ITEM_CHARGED) {
            st.charged -= c;
            st.writing_charged = c;
        }
        if it.is(ITEM_SESSION) {
            st.session_bytes -= c;
        }
        if it.sid != 0
            && let Some(held) = st.by_sid.get_mut(&it.sid)
        {
            *held -= c;
            if *held == 0 {
                st.by_sid.remove(&it.sid);
            }
        }
        if it.is(ITEM_PONG) {
            st.pongs -= 1;
        }
        // The ring halves at a quarter full, so a drained queue does not keep its peak.
        let cap = st.ring.capacity();
        if cap > MIN_RING && st.ring.len() <= cap / 4 {
            st.ring.shrink_to(cap / 2);
        }
        Some(it)
    }

    /// Gives back the cost of the item the writer held (`written`), returning its retained tally (if any).
    fn written(&self) -> Option<Arc<SessionTally>> {
        let mut st = self.lock();
        self.release(st.writing_charged);
        st.webhook -= st.writing_webhook;
        st.writing_webhook = 0;
        st.writing = 0;
        st.writing_charged = 0;
        st.writing_tally.take()
    }

    async fn run(self: Arc<Self>, mut ws: Box<dyn WsWriter>) {
        self.write_all(&mut *ws).await;
        drop(ws);
        // Refund all charges, including unused CLOSE reservations on replaced uplinks.
        let (timer, released) = {
            let mut st = self.lock();
            let released = self.drop_locked(&mut st);
            st.writer_done = true;
            (st.close_timer.take(), released)
        };
        release_tallies(released);
        if let Some(t) = timer {
            t.abort();
        }
        self.ended.send_replace(true);
    }

    async fn write_all(&self, ws: &mut dyn WsWriter) {
        loop {
            let next = {
                let mut st = self.lock();
                match Self::pop(&mut st) {
                    Some(it) => Some(it),
                    None if st.done => return,
                    None => None,
                }
            };
            let Some(it) = next else {
                self.wake.notified().await;
                continue;
            };
            if it.is(ITEM_MARK) {
                let removed = self.lock().tallies.remove(&it.sid);
                if let Some(t) = removed {
                    t.release();
                }
                continue;
            }
            if it.close != 0 {
                if let Some(t) = self.written() {
                    t.release();
                }
                // Abort wins even if close is ready simultaneously.
                if self.abort.is_aborted() {
                    return;
                }
                let closed = tokio::select! {
                    biased;
                    () = self.abort.aborted() => true,
                    r = tokio::time::timeout(self.timeout, ws.close(it.close)) => r.is_ok(),
                };
                if !closed {
                    self.abort.abort();
                    self.write_failed();
                }
                return;
            }
            let data_len = it.data.len();
            let is_tunnel = it.is(ITEM_TUNNEL);
            let item_sid = it.sid;
            let res = if self.abort.is_aborted() {
                Err(io::Error::from(io::ErrorKind::NotConnected))
            } else {
                tokio::select! {
                    biased;
                    () = self.abort.aborted() => Err(io::Error::from(io::ErrorKind::NotConnected)),
                    r = tokio::time::timeout(self.timeout, ws.write(it.is(ITEM_TEXT), it.data)) => {
                        r.unwrap_or_else(|_| Err(io::Error::from(io::ErrorKind::TimedOut)))
                    }
                }
            };
            let tally = self.written();
            if let Some(t) = tally {
                if res.is_ok() {
                    delivered(is_tunnel, item_sid, data_len, &t);
                }
                t.release();
            }
            if res.is_err() {
                self.abort.abort();
                self.write_failed();
                let released = {
                    let mut st = self.lock();
                    self.drop_locked(&mut st)
                };
                release_tallies(released);
                return;
            }
        }
    }
}

fn delivered(is_tunnel: bool, sid: u32, data_len: usize, t: &SessionTally) {
    if is_tunnel {
        t.add_from_node(data_len.saturating_sub(wire::HEADER_LEN) as u64);
    } else if sid != 0 {
        t.add_to_node(data_len.saturating_sub(wire::HEADER_LEN) as u64);
    } else {
        t.add_from_node(data_len as u64);
    }
}

fn release_tallies(tallies: Vec<Arc<SessionTally>>) {
    for t in tallies {
        t.release();
    }
}

#[cfg(test)]
#[path = "outq_tests.rs"]
mod tests;
