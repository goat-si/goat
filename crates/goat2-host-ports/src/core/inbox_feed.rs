//! What the inbox feed publishes (moved from goat2-host `core/inbox_feed.rs`, PART_HOT Wave 2 W2-ports):
//! the WebSocket router and `WsHost` name these types. The feed's state ([InboxFeed]) is here too; the task
//! that recomputes the list stays in core.

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};

use goat2_contracts::{DecisionItem, ThreadId};
use tokio::sync::watch;

/// One published inbox: the open items, newest first, as [crate::bot::decisions::inbox] orders
/// them, and the threads whose items it leaves out because they could not be read (C5-31),
/// computed once per published list for every subscription.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InboxList {
    pub items: Vec<DecisionItem>,
    pub unreadable: Option<goat2_contracts::InboxUnreadable>,
}

impl std::ops::Deref for InboxList {
    type Target = Vec<DecisionItem>;
    fn deref(&self) -> &Vec<DecisionItem> {
        &self.items
    }
}

/// A list with every thread read.
impl From<Vec<DecisionItem>> for InboxList {
    fn from(items: Vec<DecisionItem>) -> Self {
        Self {
            items,
            unreadable: None,
        }
    }
}

impl PartialEq<Vec<DecisionItem>> for InboxList {
    fn eq(&self, items: &Vec<DecisionItem>) -> bool {
        self.unreadable.is_none() && self.items == *items
    }
}

/// C5-31's `unreadable` for these damaged threads: sorted, each once, the first
/// [goat2_contracts::limits::INBOX_UNREADABLE_IDS_MAX] of them and how many there are; None for
/// none.
pub fn unreadable_of(mut threads: Vec<ThreadId>) -> Option<goat2_contracts::InboxUnreadable> {
    threads.sort_unstable();
    threads.dedup();
    if threads.is_empty() {
        return None;
    }
    let total = u32::try_from(threads.len()).unwrap_or(u32::MAX);
    threads.truncate(goat2_contracts::limits::INBOX_UNREADABLE_IDS_MAX);
    Some(goat2_contracts::InboxUnreadable {
        thread_ids: threads,
        total,
    })
}

/// A published list, shared by every subscription.
pub type InboxItems = Arc<InboxList>;

/// Why the feed has no list: its last read failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InboxReadFailed {
    #[error(transparent)]
    Read(#[from] crate::bot::decisions::InboxError),
    #[error("the inbox could not be read")]
    Failed,
}

/// What the feed publishes: the open items, or why the last read failed.
pub type InboxState = Result<InboxItems, InboxReadFailed>;

/// Host state of the feed: the published list once the feed started, how many times it
/// recomputed the list (a test hook), the wake from appended lines and the recompute in flight.
#[derive(Debug, Default)]
pub struct InboxFeed {
    pub items: OnceLock<watch::Sender<InboxState>>,
    pub recomputes: AtomicU64,
    /// Reads that failed so far (a test probe).
    pub failed_reads: AtomicU64,
    /// Woken by [Host::publish] for lines that change open requests or a queue ([touches_inbox]).
    pub poke: watch::Sender<u64>,
    /// The recompute in flight: a blocking job holding a Host clone that reads the store, so
    /// shutdown waits for it ([InboxFeed::take_job]).
    pub job: Mutex<Option<tokio::task::AbortHandle>>,
    /// Tests: each recompute sleeps this long first.
    #[cfg(any(test, feature = "test-support"))]
    pub compute_delay_ms: AtomicU64,
    /// Test probes (no behaviour depends on them): recomputes started, a hold every recompute
    /// takes before it reads (a test holds it to park recomputes), the newest cardSeq the feed
    /// has taken in, the pokes and route generation it has seen, and whether it has nothing
    /// owed, waiting or running ([Host::inbox_feed_settled]).
    pub computes_started: AtomicU64,
    pub hold: tokio::sync::RwLock<()>,
    pub probe: Mutex<Probe>,
}

impl InboxFeed {
    /// The current list (or why there is none) and every change; None until the host started
    /// the feed.
    pub fn watch(&self) -> Option<watch::Receiver<InboxState>> {
        self.items.get().map(watch::Sender::subscribe)
    }

    /// How many times the feed computed the inbox so far (the first one at host start included).
    pub fn recomputes(&self) -> u64 {
        self.recomputes.load(Ordering::SeqCst)
    }

    /// Tests: reads of the inbox that failed so far.
    pub fn failed_reads(&self) -> u64 {
        self.failed_reads.load(Ordering::SeqCst)
    }

    /// Lines were appended that can change the inbox without any card field showing it.
    pub fn poke(&self) {
        // Counting a poke and waking the feed are one step (a watch), so the feed never counts
        // a poke whose wake is still on its way.
        self.poke.send_modify(|n| *n += 1);
    }

    /// Tests: parks every recompute (before it reads anything) until the guard drops.
    pub async fn hold_recomputes(&self) -> tokio::sync::RwLockWriteGuard<'_, ()> {
        self.hold.write().await
    }

    /// Tests: a recompute is owed (a change came after the last one started), and whether its
    /// coalescing window is open (it opens only while no recompute runs).
    pub fn owed(&self) -> (bool, bool) {
        let probe = self.probe.lock().unwrap_or_else(|p| p.into_inner());
        (probe.owed, probe.window_open)
    }

    /// Tests: the newest cardSeq the feed has taken in.
    pub fn card_seq_seen(&self) -> u64 {
        self.probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .card_seq
    }

    /// Tests: how many recomputes started (a held one counts as started).
    pub fn recomputes_started(&self) -> u64 {
        self.computes_started.load(Ordering::SeqCst)
    }

    /// Tests: the feed has taken in every card up to `newest_card_seq`, every poke and the
    /// route generation `route_gen`, and has no recompute owed, waiting or running.
    /// The targets are read first, then the feed's state in one locked snapshot (the feed
    /// writes it once per loop turn), so idle and progress always belong together.
    pub fn settled(&self, newest_card_seq: u64, route_gen: u64) -> bool {
        let pokes = *self.poke.borrow();
        let probe = self.probe.lock().unwrap_or_else(|p| p.into_inner());
        probe.idle
            && probe.card_seq >= newest_card_seq
            && probe.pokes >= pokes
            && probe.routes >= route_gen
    }
}

/// The feed's state for the test probes, written once per loop turn under one lock.
#[derive(Debug, Default)]
pub struct Probe {
    idle: bool,
    owed: bool,
    window_open: bool,
    /// Newest cardSeq taken in from the ordered relay (or a full reread's store cursor).
    card_seq: u64,
    /// Pokes and route generation taken in.
    pokes: u64,
    routes: u64,
}

impl Probe {
    pub fn note(&mut self, idle: bool, owed: bool, window_open: bool, progress: (u64, u64, u64)) {
        self.idle = idle;
        self.owed = owed;
        self.window_open = window_open;
        self.card_seq = self.card_seq.max(progress.0);
        self.pokes = self.pokes.max(progress.1);
        self.routes = self.routes.max(progress.2);
    }
}

impl InboxFeed {
    /// The recompute in flight, if any (shutdown, once the feed task has ended).
    pub fn take_job(&self) -> Option<tokio::task::AbortHandle> {
        self.job.lock().expect("inbox job").take()
    }
}
