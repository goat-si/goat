//! The cards feed client state and its push flush.

use super::*;

/// What a cards subscription has told its client, as far as a later answer needs it.
pub(super) struct CardsClient {
    /// The cursor of the last `cards_caught_up` sent: the client's resume cursor (live frames do
    /// not move it). `None` until the first answer of a subscription without a cursor.
    pub(super) cursor: Option<CardCursor>,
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
    /// push/1 `foldLaunched`: which launched threads fold, what they were sent, their summaries.
    pub(super) fold: Option<push_fold::LaunchFolds>,
    /// push/1 `foldLaunched`: the cards the last answer sent (or confirmed through `known`), the
    /// only versions the fold may treat as the client's after it ([CardsClient::refold]).
    pub(super) answer_sent: Vec<goat2_contracts::ThreadCard>,
    /// push/1: the next caught_up goes whole, never as a delta: an answer for the client's cursor (it may
    /// have sent a cards_reset) or a machine-scoped reset came since the last one, so the client's cursor
    /// may have dropped entries a delta would leave out (goat2_perf_mobile_fleet P2).
    pub(super) whole_next: bool,
}

/// push/1 on one cards subscription: the connection's policy and the subscription's options.
pub(super) struct CardsPush {
    pub(super) policy: Arc<push::PushPolicy>,
    pub(super) options: goat2_contracts::CardsOptions,
    /// `set_cards_open` frames for this subscription.
    pub(super) open: mpsc::UnboundedReceiver<Vec<goat2_contracts::CardKey>>,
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
    pub(super) fn card_frame(&mut self, tx: &Tx, sub_id: &str, card: goat2_contracts::ThreadCard) {
        let key = push::key_of(&card);
        if let Some(fold) = self.fold.as_mut() {
            let focused = self.policy.as_ref().is_some_and(|p| p.focused(&key));
            if fold.on_card(&card, focused) == push_fold::Verdict::Withhold {
                return;
            }
        }
        self.send_card(tx, sub_id, key, card);
        self.release_unfolded(tx, sub_id);
        // a summary waits for the flush only while cards are held (it follows them)
        if !self.coalescing() || self.held.is_empty() {
            self.send_folds(tx, sub_id);
        }
    }

    /// A card frame past the fold: held under the policy, else sent now.
    pub(super) fn send_card(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        key: push::CardKey,
        card: goat2_contracts::ThreadCard,
    ) {
        match self
            .policy
            .as_ref()
            .filter(|p| p.holds(&key))
            .and_then(|p| p.window())
        {
            Some(window) => self.held.hold(card, window),
            None => {
                self.held.forget(&key);
                send(
                    tx,
                    HostFrame::CardChanged {
                        sub_id: sub_id.to_owned(),
                        card: Box::new(card),
                    },
                );
            }
        }
    }

    /// A live remote change: a card as [CardsClient::card_frame]; a removal after what is held.
    pub(super) fn remote_change(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        machine: &Arc<MachineRef>,
        change: &CardChange,
    ) {
        match change {
            CardChange::Changed(card) => self.card_frame(tx, sub_id, (**card).clone()),
            CardChange::Removed { thread_id, .. } => {
                let key = (Some(machine.node_id.clone()), thread_id.clone());
                self.held.forget(&key);
                self.flush_held(tx, sub_id);
                send_remote_change(tx, sub_id, machine, change);
                if let Some(fold) = self.fold.as_mut() {
                    fold.on_removed(&key);
                }
                self.release_unfolded(tx, sub_id);
                self.send_folds(tx, sub_id);
            }
        }
    }

    /// A machine-scoped reset is about to go out: what is held goes first, and the fold forgets
    /// that machine's cards.
    pub(super) fn machine_reset(&mut self, tx: &Tx, sub_id: &str, node: &str) {
        self.flush_held(tx, sub_id);
        self.whole_next = true;
        if let Some(fold) = self.fold.as_mut() {
            fold.drop_machine(node);
        }
        self.release_unfolded(tx, sub_id);
        self.send_folds(tx, sub_id);
    }

    /// Launched threads that just stopped being folded (their launcher snoozed, settled, removed, or an
    /// answer started over) get the version the client lacks, through the same hold rules.
    pub(super) fn release_unfolded(&mut self, tx: &Tx, sub_id: &str) {
        let Some(fold) = self.fold.as_mut() else {
            return;
        };
        for card in fold.release() {
            let key = push::key_of(&card);
            self.send_card(tx, sub_id, key, card);
        }
    }

    /// `launch_fold` for every launcher whose summary changed (after what is held).
    pub(super) fn send_folds(&mut self, tx: &Tx, sub_id: &str) {
        let Some(fold) = self.fold.as_mut() else {
            return;
        };
        let changed = fold.take_changed();
        if changed.is_empty() {
            return;
        }
        if !self.held.is_empty() {
            self.held.flush(tx, sub_id);
        }
        for (launcher, summary) in changed {
            send(
                tx,
                HostFrame::LaunchFold {
                    sub_id: sub_id.to_owned(),
                    launcher,
                    summary,
                },
            );
        }
    }

    /// After an answer: the fold starts over from every card the client now holds.
    pub(super) fn refold(
        &mut self,
        host: &Arc<dyn WsHost>,
        remote: Option<&RemoteSide>,
        tx: &Tx,
        sub_id: &str,
    ) {
        let sent = std::mem::take(&mut self.answer_sent);
        let Some(fold) = self.fold.as_mut() else {
            return;
        };
        let mut deferred = Vec::new();
        let mut all: Vec<goat2_contracts::ThreadCard> = host
            .store()
            .cards_after(None)
            .cards
            .into_iter()
            .map(|card| {
                let (card, unknown) = host.serve_snapshot_card(card);
                if unknown {
                    deferred.push(card.id.clone());
                }
                card
            })
            .collect();
        if let Some(r) = remote {
            for m in r.hub.answer(None).machines {
                if !r.machines.contains_key(&m.cursor.node_id) {
                    continue;
                }
                for change in m.changes {
                    if let CardChange::Changed(card) = change {
                        all.push((*card).clone());
                    }
                }
            }
        }
        fold.reset(all.iter(), &sent);
        self.release_unfolded(tx, sub_id);
        self.send_folds(tx, sub_id);
        host.refresh_snapshot_cards(deferred);
    }

    /// `set_cards_open`: threads that stop being folded get their newest version now.
    pub(super) fn set_open(&mut self, tx: &Tx, sub_id: &str, open: &[goat2_contracts::CardKey]) {
        let Some(fold) = self.fold.as_mut() else {
            error(
                tx,
                Some(sub_id.to_owned()),
                None,
                "bad_frame",
                "set_cards_open needs foldLaunched",
            );
            return;
        };
        for card in fold.set_open(open) {
            let key = push::key_of(&card);
            self.send_card(tx, sub_id, key, card);
        }
        self.send_folds(tx, sub_id);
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
    client.send_folds(tx, sub_id);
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
                    },
                );
                if !tx.behind() {
                    client.cursor = Some(next);
                }
            }
        }
    }
}
