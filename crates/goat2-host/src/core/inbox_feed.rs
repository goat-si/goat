//! The inbox feed (structure/71 I-1, v1 DecisionFeed): one host-owned task keeps every open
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

/// The open items, newest first, as [crate::bot::decisions::inbox] orders them.
pub type InboxItems = Arc<Vec<DecisionItem>>;

/// Host state of the feed: the published list once the feed started, how many times it
/// recomputed the list (a test hook), the wake from appended lines and the recompute in flight.
#[derive(Debug, Default)]
pub struct InboxFeed {
    items: OnceLock<watch::Sender<InboxItems>>,
    recomputes: AtomicU64,
    /// Woken by [Host::publish] for lines that change open requests or a queue ([touches_inbox]).
    poke: tokio::sync::Notify,
    /// The recompute in flight: a blocking job holding a Host clone that reads the store, so
    /// shutdown waits for it ([InboxFeed::take_job]).
    job: Mutex<Option<tokio::task::AbortHandle>>,
    /// Tests: each recompute sleeps this long first, after counting its start here.
    #[cfg(test)]
    pub(crate) compute_delay_ms: AtomicU64,
    #[cfg(test)]
    pub(crate) computes_started: AtomicU64,
}

impl InboxFeed {
    /// The current list and every change; None until the host started the feed.
    pub fn watch(&self) -> Option<watch::Receiver<InboxItems>> {
        self.items.get().map(watch::Sender::subscribe)
    }

    /// How many times the feed computed the inbox so far (the first one at host start included).
    pub fn recomputes(&self) -> u64 {
        self.recomputes.load(Ordering::SeqCst)
    }

    /// Lines were appended that can change the inbox without any card field showing it.
    pub(crate) fn poke(&self) {
        self.poke.notify_one();
    }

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
fn compute(host: &Host, read_cards: bool) -> (Option<Seen>, Vec<DecisionItem>) {
    #[cfg(test)]
    {
        let feed = &host.inner.inbox_feed;
        feed.computes_started.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(
            feed.compute_delay_ms.load(Ordering::SeqCst),
        ));
    }
    let started = Instant::now();
    let seen = read_cards.then(|| Seen::from_cards(&host.store().cards()));
    let items = crate::bot::decisions::inbox(host);
    host.inner
        .inbox_feed
        .recomputes
        .fetch_add(1, Ordering::SeqCst);
    tracing::debug!(
        ms = started.elapsed().as_secs_f64() * 1000.0,
        items = items.len(),
        "inbox recomputed"
    );
    (seen, items)
}

/// Hook (host start): computes the first list (so the first subscriber reads it at once) and
/// starts the feed task, tracked for shutdown.
pub(crate) async fn start(host: &Host) {
    // Subscribed (and the route watch marked seen) before the first read, so no change between
    // the read and the task is lost: a route change during the read stays unseen for the task.
    let cards = host.inner.cards_tx.subscribe();
    let mut routes = crate::bot::decisions::watch(host);
    routes.borrow_and_update();
    let h = host.clone();
    let (seen, items) = match tokio::task::spawn_blocking(move || compute(&h, true)).await {
        Ok((seen, items)) => (seen.unwrap_or_default(), items),
        Err(err) => {
            tracing::error!(%err, "the first inbox read failed; the feed starts empty");
            (Seen::default(), Vec::new())
        }
    };
    let (tx, _) = watch::channel(Arc::new(items));
    if host.inner.inbox_feed.items.set(tx.clone()).is_err() {
        return;
    }
    let h = host.clone();
    let task = tokio::spawn(async move { run(h, cards, routes, seen, tx).await });
    host.track(&task);
}

type Job = tokio::task::JoinHandle<(Option<Seen>, Vec<DecisionItem>)>;

async fn run(
    host: Host,
    mut cards: broadcast::Receiver<CardUpdate>,
    mut routes: watch::Receiver<u64>,
    mut seen: Seen,
    tx: watch::Sender<InboxItems>,
) {
    // A recompute is owed (a change came after the last one started).
    let mut dirty = false;
    // Card updates were lost: the next recompute reads every card for the map.
    let mut lagged = false;
    let mut window: Option<Pin<Box<tokio::time::Sleep>>> = None;
    let mut job: Option<Job> = None;
    loop {
        tokio::select! {
            update = cards.recv() => match update {
                // The host's card relay fell behind the store and missed cards: as after a lag.
                Ok(CardUpdate::Reset(_)) => { lagged = true; dirty = true; }
                Ok(update) => dirty |= seen.affects(&update),
                Err(broadcast::error::RecvError::Lagged(_)) => { lagged = true; dirty = true; }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            changed = routes.changed() => {
                if changed.is_err() {
                    return;
                }
                routes.borrow_and_update();
                dirty = true;
            }
            () = host.inner.inbox_feed.poke.notified() => dirty = true,
            () = wait(&mut window) => {
                window = None;
                // Everything up to now is read by this recompute.
                dirty = false;
                let read_cards = std::mem::take(&mut lagged);
                let h = host.clone();
                let handle = tokio::task::spawn_blocking(move || compute(&h, read_cards));
                *host.inner.inbox_feed.job.lock().expect("inbox job") = Some(handle.abort_handle());
                job = Some(handle);
            }
            done = wait(&mut job) => {
                job = None;
                host.inner.inbox_feed.job.lock().expect("inbox job").take();
                match done {
                    Ok((read, items)) => {
                        if let Some(read) = read {
                            seen.merge(read);
                        }
                        tx.send_if_modified(|current| {
                            if **current == items {
                                return false;
                            }
                            *current = Arc::new(items);
                            true
                        });
                    }
                    Err(err) => tracing::error!(%err, "an inbox recompute failed"),
                }
            }
        }
        if dirty && window.is_none() && job.is_none() {
            window = Some(Box::pin(tokio::time::sleep(COALESCE)));
        }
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
