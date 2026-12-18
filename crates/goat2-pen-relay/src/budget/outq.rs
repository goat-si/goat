//! A socket's outbound queue (Go's `outq`, `outq.go:192-711`): one writer task sends the socket's messages in order,
//! so a room never waits on a slow peer. The contract windows bound what it holds; past them plus slack the socket is
//! aborted. Session data is charged to the socket's [`Budget`] before it is copied in and until it is written; control
//! messages (the challenge, pongs, OPEN and CLOSE frames, the close) are bounded per socket by the windows,
//! [`MAX_QUEUED_PONGS`] and the queue cap.
//!
//! The traffic tallies Go keeps here (`track`, `endSession`, `delivered`, item marks) belong to the traffic log
//! (P3-C, `traffic.go`) and arrive with its wiring.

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
use crate::contract::{MAX_QUEUED_PONGS, QUEUE_SLACK, RELAY_HEADROOM, SOCKET_WINDOW};

/// What each queued item costs beyond its buffer: its ring slot, at a quarter of the ring full at worst
/// (`itemOverhead`).
pub const ITEM_OVERHEAD: usize = 128;
/// Room for the session frames (OPEN, CLOSE) one uplink queue holds, about 960 sessions' worth, so clients that open
/// and close faster than the node reads take at most this much of its window from other sessions' data
/// (`sessionFrameRoom`).
pub const SESSION_FRAME_ROOM: usize = 256 << 10;
/// What one OPEN or CLOSE frame costs in a queue (`sessionFrameCost`).
pub const SESSION_FRAME_COST: usize = ITEM_OVERHEAD + alloc_size(wire::HEADER_LEN + 2);
/// How long a close handshake waits for the peer's close frame before the connection is dropped (coder/websocket's
/// five seconds).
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

/// One queued message. Kept small: Go's `itemOverhead` pays for four ring slots, which is what a ring at a quarter
/// full holds per item.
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

#[derive(Debug, Default)]
struct State {
    ring: VecDeque<OutItem>,
    /// What the queued items cost, the one being written excluded.
    bytes: usize,
    /// What of `bytes` the budget carries; `writing` and `writing_charged` are the same for the item being written.
    charged: usize,
    writing: usize,
    writing_charged: usize,
    /// Charged room for session frames not queued yet; `session_bytes` is what session frames hold here, reserved or
    /// queued, at most [`SESSION_FRAME_ROOM`].
    reserved: usize,
    session_bytes: usize,
    by_sid: HashMap<u32, usize>,
    pongs: usize,
    done: bool,
    writer_done: bool,
    close_timer: Option<JoinHandle<()>>,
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
    /// A queue writing to `ws` and its writer task (`newOutq`). `budget` is what session data charges (none in unit
    /// tests); `on_write_fail` runs once a write fails or times out.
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

    /// Queues a DATA frame for `sid` carrying `payload` (`offerFrameWith`): the frame is built only once its cost is
    /// charged. `before_push` runs once the charge succeeded, before the frame reaches the writer.
    pub fn offer_frame_with(&self, sid: u32, payload: &[u8], before_push: impl FnOnce()) -> bool {
        let n = wire::HEADER_LEN + payload.len();
        self.offer_built(
            n,
            sid,
            |buf| {
                buf.push(wire::FRAME_DATA);
                buf.extend_from_slice(&sid.to_le_bytes());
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
            |buf| buf.extend_from_slice(data),
            before_push,
        )
    }

    fn offer_built(
        &self,
        n: usize,
        sid: u32,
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
        let it = OutItem::new(buf.into_boxed_slice(), sid, ITEM_CHARGED);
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
        } else if st.bytes + st.writing + c > SOCKET_WINDOW + RELAY_HEADROOM + QUEUE_SLACK {
            if it.is(ITEM_CHARGED) {
                self.release(c);
            }
            self.drop_locked(&mut st);
            drop(st);
            self.abort.abort();
            self.wake.notify_one();
            return;
        }
        st.bytes += c;
        if it.is(ITEM_CHARGED) {
            st.charged += c;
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

    /// Ends the queue: gives back what its items cost and what it reserved (`dropLocked`).
    fn drop_locked(&self, st: &mut State) {
        st.done = true;
        self.release(st.charged + st.reserved);
        st.bytes = 0;
        st.charged = 0;
        st.reserved = 0;
        st.session_bytes = 0;
        st.ring = VecDeque::new();
        st.by_sid = HashMap::new();
    }

    /// What the queue holds for one session and in total, overhead included (`queued`).
    pub fn queued(&self, sid: u32) -> (usize, usize) {
        let st = self.lock();
        (
            st.by_sid.get(&sid).copied().unwrap_or(0),
            st.bytes + st.writing + st.reserved,
        )
    }

    /// Charges `n` bytes of room for session frames queued later, within the window and the budget, or nothing and
    /// false (`reserve`).
    pub fn reserve(&self, n: usize) -> bool {
        let mut st = self.lock();
        if st.done
            || st.session_bytes + n > SESSION_FRAME_ROOM
            || st.bytes + st.writing + st.reserved + n > SOCKET_WINDOW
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
        let c = it.cost();
        st.bytes -= c;
        st.writing = c;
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

    /// Gives back the cost of the item the writer held (`written`).
    fn written(&self) {
        let mut st = self.lock();
        self.release(st.writing_charged);
        st.writing = 0;
        st.writing_charged = 0;
    }

    async fn run(self: Arc<Self>, mut ws: Box<dyn WsWriter>) {
        self.write_all(&mut *ws).await;
        drop(ws);
        // Whatever way the writer ends, what the queue still has charged or reserved goes back: an admitted
        // session's unused CLOSE reservation on an uplink that closed or was replaced included.
        let timer = {
            let mut st = self.lock();
            self.drop_locked(&mut st);
            st.writer_done = true;
            st.close_timer.take()
        };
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
            if it.close != 0 {
                self.written();
                // An aborted connection is gone (Go's `CloseNow` closed it): nothing more is sent on it, and the abort
                // wins over a close that is ready at the same moment.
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
            self.written();
            if res.is_err() {
                self.abort.abort();
                self.write_failed();
                let mut st = self.lock();
                self.drop_locked(&mut st);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::budget::BudgetConfig;
    use crate::budget::pool::{Pool, Source};

    /// Blocks every write until released, as a peer that stopped reading; counts writes and closes.
    #[derive(Clone, Default)]
    struct Stalled {
        release: Arc<Notify>,
        released: Arc<AtomicBool>,
        writes: Arc<AtomicUsize>,
    }

    impl WsWriter for Stalled {
        fn write(&mut self, _text: bool, _data: Box<[u8]>) -> WriteFuture<'_, io::Result<()>> {
            let s = self.clone();
            Box::pin(async move {
                loop {
                    let n = s.release.notified();
                    if s.released.load(Ordering::SeqCst) {
                        break;
                    }
                    n.await;
                }
                s.writes.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        }

        fn close(&mut self, _code: u16) -> WriteFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    impl Stalled {
        fn release(&self) {
            self.released.store(true, Ordering::SeqCst);
            self.release.notify_waiters();
        }
    }

    #[derive(Clone, Default)]
    struct Fast {
        closes: Arc<Mutex<Vec<u16>>>,
    }

    impl WsWriter for Fast {
        fn write(&mut self, _text: bool, _data: Box<[u8]>) -> WriteFuture<'_, io::Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn close(&mut self, code: u16) -> WriteFuture<'_, ()> {
            self.closes.lock().unwrap().push(code);
            Box::pin(async {})
        }
    }

    fn budget(cfg: BudgetConfig) -> (Arc<Pool>, Budget) {
        let pool = Arc::new(Pool::new(&cfg));
        (
            Arc::clone(&pool),
            Budget::new(pool, Arc::new(Source::default())),
        )
    }

    #[test]
    fn session_frame_cost_is_go_s() {
        assert_eq!(SESSION_FRAME_COST, 136);
    }

    #[test]
    fn item_overhead_covers_a_ring_slot_at_a_quarter_full() {
        // held_internal_test.go:137-142.
        assert!(4 * std::mem::size_of::<OutItem>() <= ITEM_OVERHEAD);
    }

    #[tokio::test]
    async fn a_drained_ring_gives_back_its_peak() {
        let ws = Stalled::default();
        let q = OutQueue::start(
            Box::new(ws.clone()),
            Abort::new(),
            Duration::from_secs(3600),
            None,
            None,
        );
        for _ in 0..4096 {
            q.binary(&[0]);
        }
        let peak = q.lock().ring.capacity();
        assert!(peak >= 4000);
        ws.release();
        while !q.lock().ring.is_empty() {
            tokio::task::yield_now().await;
        }
        // One pop past a quarter full halves it, so the drained ring is far below its peak.
        assert!(
            q.lock().ring.capacity() < peak / 2,
            "{} of {peak}",
            q.lock().ring.capacity()
        );
    }

    #[tokio::test]
    async fn tiny_queued_items_count_toward_the_queue_limit_so_memory_stays_bounded() {
        // outq_test.go:53-70.
        let ws = Stalled::default();
        let abort = Abort::new();
        let q = OutQueue::start(
            Box::new(ws.clone()),
            Arc::clone(&abort),
            Duration::from_secs(3600),
            None,
            None,
        );
        let limit = SOCKET_WINDOW + RELAY_HEADROOM + QUEUE_SLACK;
        for _ in 0..limit / 32 {
            q.binary(&[0]);
        }
        let held = q.lock().ring.len();
        assert!(
            abort.is_aborted(),
            "{held} one-byte items queued without an abort"
        );
        assert!(held <= limit / 32);
        ws.release();
    }

    #[tokio::test]
    async fn queued_pongs_are_capped() {
        // outq_test.go:72-102.
        let ws = Stalled::default();
        let q = OutQueue::start(
            Box::new(ws.clone()),
            Abort::new(),
            Duration::from_secs(3600),
            None,
            None,
        );
        q.binary(&[1]);
        for _ in 0..100 {
            q.text("pong");
        }
        let held = q.lock().ring.iter().filter(|it| it.is(ITEM_PONG)).count();
        assert!(held <= MAX_QUEUED_PONGS, "{held} pongs queued");
        ws.release();
    }

    #[tokio::test]
    async fn a_closed_queue_stops_its_close_timer_when_the_writer_ends() {
        // outq_test.go:104-119.
        let ws = Fast::default();
        let q = OutQueue::start(
            Box::new(ws.clone()),
            Abort::new(),
            Duration::from_secs(3600),
            None,
            None,
        );
        q.close(1000);
        q.wait().await;
        assert!(q.lock().close_timer.is_none());
        assert_eq!(*ws.closes.lock().unwrap(), vec![1000]);
    }

    #[tokio::test]
    async fn charges_follow_go_s_size_classes_and_return_once_written() {
        let (pool, b) = budget(BudgetConfig::default());
        let ws = Stalled::default();
        let q = OutQueue::start(
            Box::new(ws.clone()),
            Abort::new(),
            Duration::from_secs(3600),
            Some(b),
            None,
        );
        // The first item goes to the writer at once and stays charged while it is written.
        assert!(q.offer_with(&[0; 5000], 0, || {}));
        assert!(q.offer_frame_with(7, &[0; 10], || {}));
        tokio::task::yield_now().await;
        // 5000 bytes take Go's 5376-byte size class; a 15-byte frame takes 16.
        assert_eq!(pool.queued(), (5376 + 128 + 16 + 128) as i64);
        let (mine, _) = q.queued(7);
        assert_eq!(mine, 16 + 128);
        ws.release();
        q.close(1000);
        q.wait().await;
        assert_eq!(pool.queued(), 0);
    }

    #[tokio::test]
    async fn a_session_frame_reservation_is_bounded_and_given_back() {
        let (pool, b) = budget(BudgetConfig::default());
        let ws = Stalled::default();
        let q = OutQueue::start(
            Box::new(ws.clone()),
            Abort::new(),
            Duration::from_secs(3600),
            Some(b),
            None,
        );
        let mut n = 0;
        while q.reserve(2 * SESSION_FRAME_COST) {
            n += 1;
        }
        assert_eq!(n, SESSION_FRAME_ROOM / (2 * SESSION_FRAME_COST));
        assert_eq!(pool.queued(), (n * 2 * SESSION_FRAME_COST) as i64);
        q.push_reserved(&wire::MuxFrame::open(1).encode(), SESSION_FRAME_COST);
        q.unreserve(SESSION_FRAME_COST);
        ws.release();
        q.close(1000);
        q.wait().await;
        assert_eq!(
            pool.queued(),
            0,
            "the writer's end gives back every reservation"
        );
    }

    #[tokio::test]
    async fn a_stalled_write_times_out_aborts_and_reports_once() {
        let ws = Stalled::default();
        let abort = Abort::new();
        let failed = Arc::new(AtomicUsize::new(0));
        let f = Arc::clone(&failed);
        let q = OutQueue::start(
            Box::new(ws.clone()),
            Arc::clone(&abort),
            Duration::from_millis(50),
            None,
            Some(Box::new(move || {
                f.fetch_add(1, Ordering::SeqCst);
            })),
        );
        q.binary(&[1]);
        q.wait().await;
        assert!(abort.is_aborted());
        assert_eq!(failed.load(Ordering::SeqCst), 1);
    }
}
