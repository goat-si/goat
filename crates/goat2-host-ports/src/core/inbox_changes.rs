//! Which appended lines and card updates can change the inbox (moved from goat2-host-core
//! `core/inbox_feed.rs`, host free). The feed that recomputes it stays in core.

use std::collections::HashMap;

use goat2_contracts::{
    BotId, Epoch, LatestRunOutcome, LogEvent, NeedsYou, RunId, ThreadCard, ThreadId, ThreadStatus,
    TurnItemBody,
};

use crate::api::CardUpdate;

/// Lines that can change the inbox while no card field the feed compares changes: a request
/// opened or closed (a usage limit closing under a later open request leaves the card's counts,
/// needsYou and needsYouAt as they were), a request's waiting item completed (an item's
/// questions and approval prompt come from it, and it may follow its request.opened, v1
/// DecisionFeed invalidates on these turn items too), and a queue change (a cancelled,
/// delivered or steered input can be the wake that routes a worker's item to its parent,
/// goat2-host-core `bot::routing`).
pub fn touches_inbox(event: &LogEvent) -> bool {
    match event {
        LogEvent::RequestOpened(_)
        | LogEvent::RequestResolved(_)
        | LogEvent::InputChanged(_)
        | LogEvent::InputDelivered(_)
        | LogEvent::InputSteering(_)
        | LogEvent::InputSteerRead(_) => true,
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
/// (goat2-host-core `bot::routing::routed_to`). Fenced, settled and snoozed are kept too: they change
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
pub struct Seen {
    by_thread: HashMap<ThreadId, (u64, Relevant)>,
}

impl Seen {
    pub fn from_cards(cards: &[ThreadCard]) -> Self {
        Self {
            by_thread: cards
                .iter()
                .filter(|c| c.machine.is_none())
                .map(|c| (c.id.clone(), (c.card_seq, Relevant::of(c))))
                .collect(),
        }
    }

    /// Whether this update can change the inbox; remembers the card.
    pub fn affects(&mut self, update: &CardUpdate) -> bool {
        match update {
            // A refresh serves the same card again with UI state changed (unread): compared like
            // a changed card (its cardSeq may be the one already seen).
            CardUpdate::RefreshedMany(cards) => {
                // Every card is remembered, so this does not stop at the first one that matters.
                let mut any = false;
                for card in cards.iter() {
                    any |= self.affects(&CardUpdate::Refreshed(card.clone()));
                }
                any
            }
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
            CardUpdate::BotChanged(_)
            | CardUpdate::BotProposalChanged(_)
            | CardUpdate::BotRemoved { .. }
            | CardUpdate::BotWorkChanged { .. }
            | CardUpdate::ProactiveChanged { .. } => false,
            // The host's card relay missed cards (core::card_forward): the feed loop reads every
            // card again, as after a lag.
            CardUpdate::Reset(_) => true,
        }
    }

    /// After a lag (card updates were lost), take every card read by the recompute, keeping what
    /// this map learned since from newer updates, and forget threads that were deleted.
    pub fn merge(&mut self, read: Seen) {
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

/// The cardSeq of an update the store's ordered relay carries (core::card_forward, the only
/// source of Changed and Removed): a Refreshed card comes straight from the host, out of that
/// order, so it never moves the probe's watermark.
pub fn card_seq(update: &CardUpdate) -> Option<u64> {
    match update {
        CardUpdate::Changed(card) if card.machine.is_none() => Some(card.card_seq),
        CardUpdate::Removed { card_seq, .. } => Some(*card_seq),
        _ => None,
    }
}
