//! The cards feed client state and its push flush.

use super::*;

/// What a cards subscription has told its client, as far as a later answer needs it.
pub(super) struct CardsClient {
    pub(super) local_management: bool,
    pub(super) pages: Option<project_pages::ProjectFeed>,
    /// The cursor of the last `cards_caught_up` sent: the client's resume cursor (live frames do
    /// not move it). `None` until the first answer of a subscription without a cursor.
    pub(super) cursor: Option<CardCursor>,
    /// Client's event-log lineage ID on resume (replaced with the host's active ID once caught up).
    pub(super) event_log_id: Option<String>,
    /// Bots the client may still show: every bot sent, less the removals that were queued.
    pub(super) bots: HashSet<BotId>,
    /// push/1: the connection's policy (None on a host without push/1 and on peer streams).
    pub(super) policy: Option<Arc<push::PushPolicy>>,
    /// push/1: card frames held back under the policy.
    pub(super) held: push::HeldCards,
    /// push/1 with coalescing on: every local change up to this cardSeq since the last answer went
    /// out or is held, so a caught_up may carry it as the local cursor.
    pub(super) local_sent: Option<u64>,
    /// push/1: the card versions a cursorless client holds (answered while it has no cursor).
    pub(super) known: Option<goat2_contracts::KnownCards>,
    /// push/1: the next caught_up goes whole, never as a delta: an answer for the client's cursor (it may
    /// have sent a cards_reset) or a machine-scoped reset came since the last one, so the client's cursor
    /// may have dropped entries a delta would leave out (goat2_perf_mobile_fleet P2).
    pub(super) whole_next: bool,
    /// When the changed page counts of a `foldDescendants` subscription go out.
    pub(super) pages_due: Option<tokio::time::Instant>,
}

/// Optional UI features. Peer feeds always pass None.
#[derive(Default)]
pub(super) struct FeedOptions {
    pub(super) local_management: bool,
    pub(super) pages: Option<project_pages::ProjectFeed>,
    pub(super) policy: Option<Arc<push::PushPolicy>>,
    pub(super) options: goat2_contracts::CardsOptions,
    pub(super) cold_unread_warmed: Option<Arc<AtomicBool>>,
}

impl CardsClient {
    pub(super) fn coalescing(&self) -> bool {
        self.policy.as_ref().is_some_and(|p| p.window().is_some())
    }

    /// A local change (card or removal) at this cardSeq went out or is held.
    pub(super) fn local_live(&mut self, card_seq: u64) {
        if self.coalescing() {
            self.local_sent = Some(self.local_sent.unwrap_or(0).max(card_seq));
        }
    }

    /// The local part of a caught_up moves up to what went out live (push/1); never back.
    pub(super) fn advance_local(&self, cursor: &mut CardCursor) {
        if let Some(seq) = self.local_sent {
            cursor.card_seq = cursor.card_seq.max(seq);
        }
    }

    /// One card frame: held under the policy, else sent now (after dropping an older held one).
    /// `source`: the broadcast card it was served from, whose frame every subscription serving
    /// the same card shares (Perf-R8).
    pub(super) fn card_frame(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        card: goat2_contracts::ThreadCard,
        source: &Arc<goat2_contracts::ThreadCard>,
    ) {
        let key = push::key_of(&card);
        match self
            .policy
            .as_ref()
            .filter(|p| p.holds(&key))
            .and_then(|p| p.window())
        {
            Some(window) => self.held.hold(card, window),
            None => {
                self.held.forget(&key);
                send_card(&FANOUT, tx, sub_id, source, card);
            }
        }
    }

    /// A live remote change: a card as [CardsClient::card_frame] without cloning unless held; a
    /// removal after what is held.
    pub(super) fn remote_change(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        machine: &Arc<MachineRef>,
        change: &CardChange,
    ) {
        match change {
            CardChange::Changed(card) => {
                let window = self.policy.as_ref().and_then(|p| p.window());
                if window.is_none() && self.held.is_empty() {
                    send_card_ref(&FANOUT, tx, sub_id, card);
                    return;
                }
                let key = push::key_of(card);
                match window.filter(|_| self.policy.as_ref().is_some_and(|p| p.holds(&key))) {
                    Some(window) => self.held.hold((**card).clone(), window),
                    None => {
                        self.held.forget(&key);
                        send_card_ref(&FANOUT, tx, sub_id, card);
                    }
                }
            }
            CardChange::Removed { thread_id, .. } => {
                let key = (Some(machine.node_id.clone()), thread_id.clone());
                self.held.forget(&key);
                self.flush_held(tx, sub_id);
                send_remote_change(tx, sub_id, machine, change);
            }
        }
    }

    /// A machine-scoped reset is about to go out: what is held goes first.
    pub(super) fn machine_reset(&mut self, tx: &Tx, sub_id: &str) {
        self.flush_held(tx, sub_id);
        self.whole_next = true;
    }

    /// The next time something kept back by a window goes out: coalesced cards or page counts.
    pub(super) fn next_flush(&mut self) -> Option<tokio::time::Instant> {
        let waits = |pages: &project_pages::ProjectFeed| {
            !pages.has_pending_flush() && pages.hidden.has_page_updates()
        };
        if self.pages_due.is_none() && self.pages.as_ref().is_some_and(waits) {
            self.pages_due = Some(tokio::time::Instant::now() + project_pages::PAGE_UPDATE_EVERY);
        }
        self.held.deadline.into_iter().chain(self.pages_due).min()
    }

    /// Changed page counts, after the cards they no longer count.
    pub(super) fn flush_pages(&mut self, tx: &Tx, sub_id: &str) {
        if self
            .pages_due
            .is_none_or(|at| at > tokio::time::Instant::now())
            || tx.behind()
        {
            return;
        }
        self.pages_due = None;
        self.flush_held(tx, sub_id);
        if let Some(pages) = self.pages.as_ref().filter(|p| !p.has_pending_flush()) {
            pages.hidden.send_page_updates(tx, sub_id);
        }
    }

    /// The held cards to send before a changed card of this machine, or None when it stays held.
    pub(super) fn local_changed(
        &self,
        card: &goat2_contracts::ThreadCard,
    ) -> Option<Vec<project_pages::ChildKey>> {
        match &self.pages {
            Some(pages) => pages.hidden.local_changed(card),
            None => Some(Vec::new()),
        }
    }

    /// As [CardsClient::local_changed], for a refresh at the same `cardSeq`.
    pub(super) fn local_refreshed(
        &self,
        card: &goat2_contracts::ThreadCard,
    ) -> Option<Vec<project_pages::ChildKey>> {
        match &self.pages {
            Some(pages) => pages.hidden.local_refreshed(card),
            None => Some(Vec::new()),
        }
    }

    /// Send what is held before any other frame of the subscription.
    pub(super) fn flush_held(&mut self, tx: &Tx, sub_id: &str) {
        if !self.held.is_empty() {
            self.held.flush(tx, sub_id);
        }
    }

    /// How a later caught_up goes out under push/1. None: whole, as without push/1. Some(None):
    /// not at all (a flush's caught_up that would repeat the client's cursor). Some(Some(c)): as
    /// a delta, `c.remotes` only the entries that moved. Never for the first caught_up, nor when
    /// a machine left the cursor or the local epoch changed.
    pub(super) fn delta_from(
        &self,
        cursor: &CardCursor,
        first: bool,
        from_flush: bool,
    ) -> Option<Option<CardCursor>> {
        if first || self.whole_next || !self.coalescing() {
            return None;
        }
        let prev = self.cursor.as_ref()?;
        if prev == cursor {
            return from_flush.then_some(None);
        }
        if prev.epoch != cursor.epoch
            || prev
                .remotes
                .iter()
                .any(|p| !cursor.remotes.iter().any(|c| c.node_id == p.node_id))
        {
            return None;
        }
        Some(Some(CardCursor {
            epoch: cursor.epoch.clone(),
            card_seq: cursor.card_seq,
            remotes: cursor
                .remotes
                .iter()
                .filter(|c| !prev.remotes.contains(c))
                .cloned()
                .collect(),
        }))
    }
}

/// push/1: the held cards go out, then one caught_up that carries them (when it moves the cursor).
pub(super) fn flush_push(
    tx: &Tx,
    sub_id: &str,
    client: &mut CardsClient,
    remote: Option<&mut RemoteSide>,
) {
    client.flush_held(tx, sub_id);
    match remote {
        Some(r) => {
            if r.waiting.is_none() {
                r.caught_up_from_flush(tx, sub_id, client);
            }
        }
        None => {
            if tx.behind() {
                return;
            }
            let Some(prev) = client.cursor.clone() else {
                return;
            };
            let mut next = prev.clone();
            client.advance_local(&mut next);
            if next != prev {
                send(
                    tx,
                    HostFrame::CardsCaughtUp {
                        remotes_truncated: Vec::new(),
                        sub_id: sub_id.to_owned(),
                        cursor: next.clone(),
                        delta: false,
                        event_log_id: client.event_log_id.clone(),
                    },
                );
                if !tx.behind() {
                    client.cursor = Some(next);
                }
            }
        }
    }
}
