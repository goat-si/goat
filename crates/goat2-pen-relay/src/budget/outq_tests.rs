use std::sync::atomic::AtomicUsize;

use super::*;
use crate::budget::BudgetConfig;
use crate::budget::pool::{Pool, Source};
use crate::clock::SystemClock;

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

#[tokio::test]
async fn tunnel_frames_and_session_tallies_count_delivered_payload_bytes() {
    let traffic = crate::accounting::Traffic::new(Arc::new(SystemClock));
    let tally = SessionTally::new(&traffic, "abcdefghijklmnopqrstuvwxyz", false);
    let ws = Fast::default();
    let q = OutQueue::start(
        Box::new(ws),
        Abort::new(),
        Duration::from_secs(5),
        None,
        None,
    );
    assert!(q.track(42, Arc::clone(&tally)));
    assert!(q.offer_tunnel_frame_with(7, 42, b"hello", || {}));
    q.end_session(42);
    q.close(1000);
    q.wait().await;
    let live = tally.take_live();
    assert_eq!((live.to, live.from), (0, 5));
}

#[tokio::test]
async fn a_webhook_frame_beside_a_full_window_neither_aborts_nor_crowds_out_sessions() {
    let ws = Stalled::default();
    let abort = Abort::new();
    let (pool, b) = budget(BudgetConfig::default());
    let q = OutQueue::start(
        Box::new(ws.clone()),
        Arc::clone(&abort),
        Duration::from_secs(3600),
        Some(b),
        None,
    );
    let limit = SOCKET_WINDOW + RELAY_HEADROOM + QUEUE_SLACK;
    let message = vec![0; 64 << 10];
    // As much as other traffic may queue, short of one message.
    for _ in 0..limit / (message.len() + ITEM_OVERHEAD) - 1 {
        q.binary(&message);
    }
    assert!(q.offer_webhook(vec![0; 1 << 20].into()));
    q.binary(&message);
    assert!(
        !abort.is_aborted(),
        "the frame does not count toward the cap"
    );
    ws.release();
    while pool.queued() != 0 {
        tokio::task::yield_now().await;
    }
    let st = q.lock();
    assert_eq!((st.webhook, st.writing_webhook, st.bytes), (0, 0, 0));
}
