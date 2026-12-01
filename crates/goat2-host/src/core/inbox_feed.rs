//! The inbox feed (docs/structure/71 I-1, v1 DecisionFeed): one host-owned task keeps every open
//! decision item ([crate::bot::decisions::inbox]) in a watch channel that each `subscribe_inbox`
//! subscription reads, so the list is computed once per change for every client.
//!
//! [crate::bot::decisions::inbox] blocks (it reads every card's fold and the log of each thread
//! with an open request), so it runs in `spawn_blocking`, at most one at a time, never more often
//! than once per [COALESCE] window: a change during a recompute marks the feed dirty and one more
//! recompute follows it. It runs when routing changes ([crate::bot::decisions::watch]), when an
//! appended line opens or closes a request or changes a queue ([touches_inbox], from
//! [Host::publish]), and when a card changes a field the inbox can depend on ([Relevant]); card
//! churn from a streaming run (appliedSeq, excerpt, timestamps, usage) triggers nothing. A list
//! equal to the last one published is not published again.
//!
//! A read that fails ([crate::bot::decisions::InboxError]), the first one at host start
//! included, publishes the failure in place of a list, never an empty or stale list as the
//! truth (C5-30; v1 DecisionFeed.ts:120-136): each subscription tells its client once
//! (`store_error`) and keeps going. The feed reads again after [RETRY] (then every
//! [RETRY_EVERY] while anyone subscribes), and at once on any change while it is failing, and
//! publishes the next list it reads.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use goat2_contracts::{
    BotId, DecisionItem, Epoch, LatestRunOutcome, LogEvent, NeedsYou, RunId, ThreadCard, ThreadId,
    ThreadStatus, TurnItemBody,
};
use tokio::sync::{broadcast, watch};

use super::Host;
use crate::api::CardUpdate;

/// Changes closer together than this share one recompute.
pub const COALESCE: Duration = Duration::from_millis(50);

/// Waits before the first reads again after a failed read.
pub const RETRY: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];
/// Wait between later reads while the inbox stays unreadable and someone subscribes.
pub const RETRY_EVERY: Duration = Duration::from_secs(5);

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
    items: OnceLock<watch::Sender<InboxState>>,
    recomputes: AtomicU64,
    /// Reads that failed so far (a test probe).
    failed_reads: AtomicU64,
    /// Woken by [Host::publish] for lines that change open requests or a queue ([touches_inbox]).
    poke: watch::Sender<u64>,
    /// The recompute in flight: a blocking job holding a Host clone that reads the store, so
    /// shutdown waits for it ([InboxFeed::take_job]).
    job: Mutex<Option<tokio::task::AbortHandle>>,
    /// Tests: each recompute sleeps this long first.
    #[cfg(test)]
    pub(crate) compute_delay_ms: AtomicU64,
    /// Test probes (no behaviour depends on them): recomputes started, a hold every recompute
    /// takes before it reads (a test holds it to park recomputes), the newest cardSeq the feed
    /// has taken in, the pokes and route generation it has seen, and whether it has nothing
    /// owed, waiting or running ([Host::inbox_feed_settled]).
    pub(crate) computes_started: AtomicU64,
    hold: tokio::sync::RwLock<()>,
    probe: Mutex<Probe>,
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
    pub(crate) fn poke(&self) {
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
struct Probe {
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
    fn note(&mut self, idle: bool, owed: bool, window_open: bool, progress: (u64, u64, u64)) {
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
    pub(crate) fn take_job(&self) -> Option<tokio::task::AbortHandle> {
        self.job.lock().expect("inbox job").take()
    }
}

/// Lines that can change the inbox while no card field the feed compares changes: a request
/// opened or closed (a usage limit closing under a later open request leaves the card's counts,
/// needsYou and needsYouAt as they were), a request's waiting item completed (an item's
/// questions and approval prompt come from it, and it may follow its request.opened, v1
/// DecisionFeed invalidates on these turn items too), and a queue change (a cancelled,
/// delivered or steered input can be the wake that routes a worker's item to its parent,
/// [crate::bot::routing]).
pub(crate) fn touches_inbox(event: &LogEvent) -> bool {
    match event {
        LogEvent::RequestOpened(_)
        | LogEvent::RequestResolved(_)
        | LogEvent::InputChanged(_)
        | LogEvent::InputDelivered(_)
        | LogEvent::InputSteering(_) => true,
        LogEvent::ItemCompleted(done) => matches!(
            done.item.body,
            TurnItemBody::UserInputRequest { .. } | TurnItemBody::ApprovalRequest { .. }
        ),
        _ => false,
    }
}

/// The card fields the inbox can depend on. The inbox reads open requests (summarized on the
/// card by status, needsYou, needsYouAt and the counts), the thread's title, bot and parent (an
/// item's `from` and `botId`, also for the thread's children), and for a parent the run and
/// archive state that route its workers' items to it or to the person
/// ([crate::bot::routing::routed_to]). Fenced, settled and snoozed are kept too: they change
/// rarely and the person's view of a thread changes with them.
///
/// What a card cannot show (a usage limit closing under a later open request, a parent's queued
/// wake cancelled while its run goes on) comes from the appended lines instead ([touches_inbox]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Relevant {
    epoch: Epoch,
    title: String,
    bot_id: Option<BotId>,
    parent: Option<ThreadId>,
    status: ThreadStatus,
    needs_you: Option<NeedsYou>,
    needs_you_at: Option<String>,
    open_asks: u32,
    open_resends: Option<u32>,
    active_run_id: Option<RunId>,
    latest_run_outcome: Option<LatestRunOutcome>,
    fenced: bool,
    archived_at: Option<String>,
    settled_at: Option<String>,
    snoozed_until: Option<String>,
}

impl Relevant {
    fn of(card: &ThreadCard) -> Self {
        Self {
            epoch: card.epoch.clone(),
            title: card.title.clone(),
            bot_id: card.bot_id.clone(),
            parent: card.parent.as_ref().map(|p| p.thread_id.clone()),
            status: card.status.clone(),
            needs_you: card.needs_you.clone(),
            needs_you_at: card.needs_you_at.clone(),
            open_asks: card.open_asks,
            open_resends: card.open_resends,
            active_run_id: card.active_run_id.clone(),
            latest_run_outcome: card.latest_run_outcome.clone(),
            fenced: card.fenced.is_some(),
            archived_at: card.archived_at.clone(),
            settled_at: card.settled_at.clone(),
            snoozed_until: card.snoozed_until.clone(),
        }
    }

    /// A card with an open request of any kind.
    fn asks(&self) -> bool {
        self.needs_you.is_some() || self.open_asks > 0 || self.open_resends.is_some()
    }
}

/// What the feed last saw of each local thread: its cardSeq and inbox fields.
#[derive(Debug, Default)]
struct Seen {
    by_thread: HashMap<ThreadId, (u64, Relevant)>,
}

impl Seen {
    fn from_cards(cards: &[ThreadCard]) -> Self {
        Self {
            by_thread: cards
                .iter()
                .filter(|c| c.machine.is_none())
                .map(|c| (c.id.clone(), (c.card_seq, Relevant::of(c))))
                .collect(),
        }
    }

    /// Whether this update can change the inbox; remembers the card.
    fn affects(&mut self, update: &CardUpdate) -> bool {
        match update {
            // A refresh serves the same card again with UI state changed (unread): compared like
            // a changed card (its cardSeq may be the one already seen).
            CardUpdate::Changed(card) | CardUpdate::Refreshed(card) => {
                // The inbox lists this host's threads only.
                if card.machine.is_some() {
                    return false;
                }
                let now = Relevant::of(card);
                match self.by_thread.get(&card.id) {
                    // Cards of one thread can arrive out of order; an older one changes nothing.
                    Some((seq, _)) if *seq > card.card_seq => false,
                    Some((_, was)) if *was == now => {
                        self.by_thread.insert(card.id.clone(), (card.card_seq, now));
                        false
                    }
                    Some(_) => {
                        self.by_thread.insert(card.id.clone(), (card.card_seq, now));
                        true
                    }
                    // A thread new since the feed last read every card: only an open request
                    // puts it in the inbox (nothing routes to a thread younger than its worker).
                    None => {
                        let asks = now.asks();
                        self.by_thread.insert(card.id.clone(), (card.card_seq, now));
                        asks
                    }
                }
            }
            CardUpdate::Removed { thread_id, .. } => {
                self.by_thread.remove(thread_id);
                true
            }
            CardUpdate::BotChanged(_) | CardUpdate::BotRemoved { .. } => false,
            // The host's card relay missed cards (core::card_forward): the feed loop reads every
            // card again, as after a lag.
            CardUpdate::Reset(_) => true,
        }
    }

    /// After a lag (card updates were lost), take every card read by the recompute, keeping what
    /// this map learned since from newer updates, and forget threads that were deleted.
    fn merge(&mut self, read: Seen) {
        let newest_read = read
            .by_thread
            .values()
            .map(|(seq, _)| *seq)
            .max()
            .unwrap_or(0);
        let mut merged = read.by_thread;
        for (id, (seq, relevant)) in self.by_thread.drain() {
            match merged.get(&id) {
                Some((read_seq, _)) if *read_seq > seq => {}
                Some(_) => {
                    merged.insert(id, (seq, relevant));
                }
                None if seq > newest_read => {
                    merged.insert(id, (seq, relevant));
                }
                None => {}
            }
        }
        self.by_thread = merged;
    }
}

/// One recompute: every card first when `read_cards`, then the inbox (in that order: a change
/// between the two is in the list or arrives as an update the map has not seen yet).
/// One recompute: the cards it read (when asked) and the items, or why they could not be read.
type Computed = (
    Option<(Seen, u64)>,
    Result<InboxList, crate::bot::decisions::InboxError>,
);

fn compute(host: &Host, read_cards: bool) -> Computed {
    let feed = &host.inner.inbox_feed;
    feed.computes_started.fetch_add(1, Ordering::SeqCst);
    // Always on a blocking thread (spawn_blocking), where a blocking read is allowed.
    let _held = feed.hold.blocking_read();
    #[cfg(test)]
    std::thread::sleep(Duration::from_millis(
        feed.compute_delay_ms.load(Ordering::SeqCst),
    ));
    let started = Instant::now();
    // Every card with the store's newest cardSeq (deletions included), read in one step.
    let seen = read_cards.then(|| {
        let read = host.store().cards_after(None);
        (Seen::from_cards(&read.cards), read.cursor.card_seq)
    });
    // Damaged threads cost only their own items; the list names them (C5-31).
    let (mut items, unreadable) = match crate::bot::decisions::inbox(host) {
        Ok(read) => (read.items, unreadable_of(read.unreadable)),
        Err(err) => return (seen, Err(err)),
    };
    // C5-21: the wire copy is clamped to the DecisionItem bounds before the change check (these
    // are fresh copies; requests are answered against the stored request, never this copy).
    for item in &mut items {
        item.clamp_for_wire();
    }
    host.inner
        .inbox_feed
        .recomputes
        .fetch_add(1, Ordering::SeqCst);
    tracing::debug!(
        ms = started.elapsed().as_secs_f64() * 1000.0,
        items = items.len(),
        "inbox recomputed"
    );
    (seen, Ok(InboxList { items, unreadable }))
}

/// Logs a change of the damaged threads the published list names (only a change, so a thread
/// that stays damaged until a restart is not logged at every recompute).
fn note_unreadable(
    was: Option<&goat2_contracts::InboxUnreadable>,
    now: Option<&goat2_contracts::InboxUnreadable>,
) {
    if was == now {
        return;
    }
    match now {
        Some(now) => tracing::warn!(
            threads = now.total,
            "inbox: some threads' decisions cannot be read (damaged log)"
        ),
        None => tracing::info!("inbox: every thread's decisions can be read again"),
    }
}

/// Hook (host start): computes the first list (so the first subscriber reads it at once) and
/// starts the feed task, tracked for shutdown.
pub(crate) async fn start(host: &Host) {
    // Subscribed (and the route watch marked seen) before the first read, so no change between
    // the read and the task is lost: a route change during the read stays unseen for the task.
    let cards = host.inner.cards_tx.subscribe();
    let mut routes = crate::bot::decisions::watch(host);
    let generation = *routes.borrow_and_update();
    let mut pokes = host.inner.inbox_feed.poke.subscribe();
    let poked = *pokes.borrow_and_update();
    let h = host.clone();
    let feed = &host.inner.inbox_feed;
    // A failed first read is published as the failure, never as an empty inbox: the feed reads
    // again after RETRY, and every subscriber is told until a list is read.
    let (seen, first) = match tokio::task::spawn_blocking(move || compute(&h, true)).await {
        Ok((read, Ok(list))) => {
            note_unreadable(None, list.unreadable.as_ref());
            (read.unwrap_or_default(), Ok(Arc::new(list)))
        }
        Ok((read, Err(err))) => {
            tracing::error!(%err, "the first inbox read failed; the feed reads again");
            feed.failed_reads.fetch_add(1, Ordering::SeqCst);
            (read.unwrap_or_default(), Err(InboxReadFailed::Read(err)))
        }
        Err(err) => {
            tracing::error!(%err, "the first inbox read failed; the feed reads again");
            feed.failed_reads.fetch_add(1, Ordering::SeqCst);
            (Default::default(), Err(InboxReadFailed::Failed))
        }
    };
    let (seen, newest) = seen;
    let failing = first.is_err();
    let (tx, _) = watch::channel(first);
    feed.probe.lock().unwrap_or_else(|p| p.into_inner()).note(
        true,
        false,
        false,
        (newest, poked, generation),
    );
    if feed.items.set(tx.clone()).is_err() {
        return;
    }
    let h = host.clone();
    let task = tokio::spawn(async move { run(h, cards, routes, pokes, seen, tx, failing).await });
    host.track(&task);
}

type Job = tokio::task::JoinHandle<Computed>;

/// When to read again after `failures` failed reads in a row.
fn retry_after(failures: u32) -> Duration {
    usize::try_from(failures)
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| RETRY.get(n).copied())
        .unwrap_or(RETRY_EVERY)
}

async fn run(
    host: Host,
    mut cards: broadcast::Receiver<CardUpdate>,
    mut routes: watch::Receiver<u64>,
    mut pokes: watch::Receiver<u64>,
    mut seen: Seen,
    tx: watch::Sender<InboxState>,
    failing: bool,
) {
    // A recompute is owed (a change came after the last one started).
    let mut dirty = false;
    // Card updates were lost: the next recompute reads every card for the map.
    // After a failed first read the map may lack cards: the next read takes every card.
    let mut lagged = failing;
    // Failed reads in a row, and the wait before the next read while failing.
    let mut failures: u32 = u32::from(failing);
    let mut retry: Option<Pin<Box<tokio::time::Sleep>>> =
        failing.then(|| Box::pin(tokio::time::sleep(retry_after(1))));
    let mut window: Option<Pin<Box<tokio::time::Sleep>>> = None;
    let mut job: Option<Job> = None;
    // The recompute in flight reads every card (its read is lost if it fails to finish).
    let mut job_reads_cards = false;
    // Test probes' progress (the newest relayed cardSeq, pokes and route generation taken in),
    // written with the idle state in one locked step at the end of each turn.
    let feed = &host.inner.inbox_feed;
    let (mut card_hw, mut pokes_hw, mut routes_hw) = (0u64, 0u64, 0u64);
    loop {
        tokio::select! {
            update = cards.recv() => match update {
                // The host's card relay fell behind the store and missed cards: as after a lag.
                Ok(CardUpdate::Reset(_)) => { lagged = true; dirty = true; }
                Ok(update) => {
                    // While failing, any change reads again at once.
                    dirty |= seen.affects(&update) || failures > 0;
                    if let Some(seq) = card_seq(&update) {
                        card_hw = card_hw.max(seq);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => { lagged = true; dirty = true; }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            changed = routes.changed() => {
                if changed.is_err() {
                    return;
                }
                routes_hw = routes_hw.max(*routes.borrow_and_update());
                dirty = true;
            }
            changed = pokes.changed() => {
                if changed.is_err() {
                    return;
                }
                pokes_hw = pokes_hw.max(*pokes.borrow_and_update());
                dirty = true;
            }
            () = wait(&mut retry) => {
                retry = None;
                // Past the first retries, read only while someone subscribes; any change still
                // reads at once, and the wait starts again.
                if failures as usize <= RETRY.len() || tx.receiver_count() > 0 {
                    dirty = true;
                } else {
                    retry = Some(Box::pin(tokio::time::sleep(RETRY_EVERY)));
                }
            }
            () = wait(&mut window) => {
                window = None;
                // Everything up to now is read by this recompute.
                dirty = false;
                let read_cards = std::mem::take(&mut lagged);
                job_reads_cards = read_cards;
                let h = host.clone();
                let handle = tokio::task::spawn_blocking(move || compute(&h, read_cards));
                *host.inner.inbox_feed.job.lock().expect("inbox job") = Some(handle.abort_handle());
                job = Some(handle);
            }
            done = wait(&mut job) => {
                job = None;
                host.inner.inbox_feed.job.lock().expect("inbox job").take();
                let read = match done {
                    Ok((read, items)) => {
                        if let Some((read, newest)) = read {
                            seen.merge(read);
                            card_hw = card_hw.max(newest);
                        }
                        items.map_err(InboxReadFailed::Read)
                    }
                    Err(err) => {
                        tracing::error!(%err, "an inbox recompute failed");
                        // Its card read (if any) is lost with it.
                        lagged |= job_reads_cards;
                        Err(InboxReadFailed::Failed)
                    }
                };
                match read {
                    Ok(items) => {
                        if failures > 0 {
                            tracing::info!(failures, "the inbox is readable again");
                        }
                        failures = 0;
                        retry = None;
                        tx.send_if_modified(|current| {
                            if current.as_ref().is_ok_and(|current| **current == items) {
                                return false;
                            }
                            let was = current.as_ref().ok().and_then(|c| c.unreadable.as_ref());
                            note_unreadable(was, items.unreadable.as_ref());
                            *current = Ok(Arc::new(items));
                            true
                        });
                    }
                    Err(err) => {
                        tracing::error!(%err, failures, "an inbox read failed; the feed reads again");
                        feed.failed_reads.fetch_add(1, Ordering::SeqCst);
                        failures = failures.saturating_add(1);
                        retry = Some(Box::pin(tokio::time::sleep(retry_after(failures))));
                        // The failure replaces the list once; the same failure again publishes
                        // nothing.
                        tx.send_if_modified(|current| {
                            if *current == Err(err) {
                                return false;
                            }
                            *current = Err(err);
                            true
                        });
                    }
                }
            }
        }
        if dirty && window.is_none() && job.is_none() {
            window = Some(Box::pin(tokio::time::sleep(COALESCE)));
        }
        feed.probe.lock().unwrap_or_else(|p| p.into_inner()).note(
            !dirty && window.is_none() && job.is_none(),
            dirty,
            window.is_some(),
            (card_hw, pokes_hw, routes_hw),
        );
    }
}

/// The cardSeq of an update the store's ordered relay carries (core::card_forward, the only
/// source of Changed and Removed): a Refreshed card comes straight from the host, out of that
/// order, so it never moves the probe's watermark.
fn card_seq(update: &CardUpdate) -> Option<u64> {
    match update {
        CardUpdate::Changed(card) if card.machine.is_none() => Some(card.card_seq),
        CardUpdate::Removed { card_seq, .. } => Some(*card_seq),
        _ => None,
    }
}

/// Awaits the future in `slot` (a select branch that never fires while the slot is empty).
async fn wait<F: Future + Unpin>(slot: &mut Option<F>) -> F::Output {
    match slot {
        Some(f) => f.await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C5-31: sorted, each once, at most 64 ids, the total counting all; none for none.
    #[test]
    fn unreadable_names_the_first_64_sorted_threads_and_counts_all() {
        assert_eq!(unreadable_of(Vec::new()), None);
        let mut threads: Vec<ThreadId> = (0..70)
            .rev()
            .map(|n| ThreadId::new(format!("t{n:02}")))
            .collect();
        threads.push(ThreadId::new("t05"));
        let unreadable = unreadable_of(threads).unwrap();
        assert_eq!(unreadable.total, 70);
        let expected: Vec<ThreadId> = (0..64).map(|n| ThreadId::new(format!("t{n:02}"))).collect();
        assert_eq!(unreadable.thread_ids, expected);
    }
    use crate::core::HostOptions;
    use crate::stall::StallRecorder;

    fn host(dir: &std::path::Path) -> Host {
        let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
        let host = Host::open(
            HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host
    }

    /// Review r1 P2: a routing change while the first list is computed at host start is not
    /// lost: the feed task finds it unseen and computes once more.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_route_change_during_the_first_read_recomputes() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        host.inner
            .inbox_feed
            .compute_delay_ms
            .store(300, Ordering::SeqCst);
        let starting = tokio::spawn({
            let host = host.clone();
            async move { host.start(&[]).await.unwrap() }
        });
        let start = Instant::now();
        while host
            .inner
            .inbox_feed
            .computes_started
            .load(Ordering::SeqCst)
            == 0
        {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "the first read never started"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        host.inner.bot.inbox_gen.send_modify(|g| *g += 1);
        starting.await.unwrap();
        host.inner
            .inbox_feed
            .compute_delay_ms
            .store(0, Ordering::SeqCst);
        let start = Instant::now();
        while host.inbox_recomputes() < 2 {
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "the route change during the first read was dropped"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        host.shutdown().await;
    }

    /// Review r1 P2: shutdown waits for a recompute in flight (a blocking job that holds a Host
    /// clone and reads the store), so the data folder can be reopened right after it returns.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_waits_for_the_recompute_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        host.start(&[]).await.unwrap();
        host.inner
            .inbox_feed
            .compute_delay_ms
            .store(400, Ordering::SeqCst);
        host.inner.inbox_feed.poke();
        let start = Instant::now();
        while host.inner.inbox_feed.job.lock().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "no recompute started"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        host.shutdown().await;
        assert_eq!(
            Arc::strong_count(&host.inner),
            1,
            "the recompute in flight still holds the host"
        );
    }
}
