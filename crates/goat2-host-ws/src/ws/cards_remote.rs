//! The remote side of the cards feed: one card stream per linked machine.

use super::*;

/// One machine as an `includeRemote` subscription has been sent it.
pub(super) struct RemoteMachine {
    pub(super) generation: Epoch,
    /// Every change of this generation at or below this seq was sent or covered by an answer. A machine's
    /// changes arrive in its seq order (one feed per machine publishes in apply order), so one mark per machine
    /// is the freshness rule: card identity is (machine, threadId), and a remote seq is never judged against a
    /// local one or another machine's.
    pub(super) delivered: u64,
    pub(super) omitted: u64,
    pub(super) synced: bool,
}

/// What a cards subscription with `includeRemote` holds for the remote machines (R-D S8; lane E's conditions
/// on the remote-card design, 2026-11-30). The hub's lock is taken only inside its own calls, which copy and
/// release; frames are sent after.
pub(super) struct RemoteSide {
    pub(super) host: Arc<dyn WsHost>,
    pub(super) hub: Arc<RemoteCards>,
    pub(super) rx: broadcast::Receiver<RemoteEvent>,
    pub(super) machines: BTreeMap<String, RemoteMachine>,
    /// The store's cursor from the last answer (the local part of every `cards_caught_up`).
    pub(super) local: Option<CardCursor>,
    /// Machine-scoped resets may go out: the subscription sent a cursor, or its first caught_up went out.
    pub(super) may_reset: bool,
    /// Some until the first caught_up of a cursorless subscription went out: the machines it still waits for.
    pub(super) waiting: Option<HashSet<String>>,
    pub(super) first_deadline: tokio::time::Instant,
    /// Machines that left before that first caught_up; their reset follows it (never before it).
    pub(super) left_early: Vec<(Arc<MachineRef>, Epoch)>,
    /// Machines to start over right after that first caught_up (reset, every card, a caught_up): one that rejoined
    /// under a new generation, or whose entry could not be served, before it (review of e13fc1e2575, P2 2 and 3).
    pub(super) restart_after_first: BTreeMap<String, ResetReason>,
    pub(super) later: Option<tokio::time::Instant>,
}

pub(super) struct PreparedBootstrap {
    pub(super) ready: Vec<goat2_mesh::remote::MachineAnswer>,
    pub(super) waiting: Vec<goat2_mesh::remote::MachineAnswer>,
}

impl RemoteSide {
    pub(super) fn new(
        host: Arc<dyn WsHost>,
        hub: Arc<RemoteCards>,
        has_cursor: bool,
        first_wait: Duration,
    ) -> Self {
        let rx = hub.subscribe();
        Self {
            host,
            hub,
            rx,
            machines: BTreeMap::new(),
            local: None,
            may_reset: has_cursor,
            waiting: (!has_cursor).then(HashSet::new),
            first_deadline: tokio::time::Instant::now() + first_wait,
            left_early: Vec::new(),
            restart_after_first: BTreeMap::new(),
            later: None,
        }
    }

    /// Reads the hub's initial full snapshot for a cross-machine paged bootstrap, separating ready
    /// peers from cold-waiting peers so local and ready remote cards can be folded in one pass.
    pub(super) fn prepare_bootstrap(&mut self) -> PreparedBootstrap {
        let answer = self.hub.answer(None);
        if let Some(waiting) = self.waiting.as_mut() {
            waiting.clear();
        }
        self.machines.clear();
        let mut ready = Vec::new();
        let mut waiting = Vec::new();
        for mut m in answer.machines {
            if !m.synced && self.waiting.is_some() && m.reachable {
                m.changes.clear();
                m.cursor.card_seq = 0;
                waiting.push(m);
            } else {
                ready.push(m);
            }
        }
        PreparedBootstrap { ready, waiting }
    }

    /// Sends the already-projected remote cards of a cross-machine bootstrap and records peer state.
    pub(super) fn finish_bootstrap(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        prepared: PreparedBootstrap,
        known: Option<&goat2_contracts::KnownCards>,
    ) {
        for m in prepared.ready.into_iter().chain(prepared.waiting) {
            let held: HashMap<&ThreadId, u64> = known
                .filter(|k| {
                    k.remotes
                        .iter()
                        .any(|r| r.node_id == m.cursor.node_id && r.epoch == m.cursor.epoch)
                })
                .map(|k| {
                    k.cards
                        .iter()
                        .filter(|c| c.node_id.as_deref() == Some(m.cursor.node_id.as_str()))
                        .map(|c| (&c.thread_id, c.card_seq))
                        .collect()
                })
                .unwrap_or_default();
            let mut present: HashSet<&ThreadId> = HashSet::new();
            for change in &m.changes {
                if let CardChange::Changed(card) = change
                    && !held.is_empty()
                {
                    present.insert(&card.id);
                    if held.get(&card.id) == Some(&card.card_seq) {
                        continue;
                    }
                }
                send_remote_change(tx, sub_id, &m.machine, change);
            }
            let mut gone: Vec<&&ThreadId> =
                held.keys().filter(|id| !present.contains(**id)).collect();
            gone.sort();
            for thread_id in gone {
                send_remote_change(
                    tx,
                    sub_id,
                    &m.machine,
                    &CardChange::Removed {
                        thread_id: (*thread_id).clone(),
                        card_seq: m.cursor.card_seq,
                    },
                );
            }
            if let Some(waiting) = self.waiting.as_mut()
                && !m.synced
                && m.reachable
            {
                waiting.insert(m.cursor.node_id.clone());
            }
            self.machines.insert(
                m.cursor.node_id,
                RemoteMachine {
                    generation: m.cursor.epoch,
                    delivered: m.cursor.card_seq,
                    omitted: m.omitted,
                    synced: m.synced,
                },
            );
        }
    }

    /// The remote part of an answer for the client's cursor: per machine a machine-scoped reset when its entry
    /// cannot be served, then what changed after it (one range read per machine, copied under the hub's lock).
    pub(super) fn answer(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        after: Option<&CardCursor>,
        known: Option<&goat2_contracts::KnownCards>,
        mut pages: Option<&mut project_pages::ProjectFeed>,
    ) {
        let answer = self.hub.answer(after.map(|c| c.remotes.as_slice()));
        let had_entry =
            |node: &str| after.is_some_and(|c| c.remotes.iter().any(|r| r.node_id == node));
        for (machine, epoch) in answer.gone {
            let mut extra_children = Vec::new();
            if let Some(pages) = pages.as_mut() {
                if pages.cross_machine() {
                    extra_children.extend(pages.hidden.release_for_departed_node(&machine.node_id));
                    extra_children.extend(pages.forget_cross_machine(
                        &machine.node_id,
                        self.host.as_ref(),
                        &self.hub,
                    ));
                } else {
                    pages.forget(&machine.node_id);
                }
            }
            if self.may_reset {
                send_machine_reset(tx, sub_id, &machine, ResetReason::ThreadMissing, epoch);
            } else {
                self.left_early.push((machine, epoch));
            }
            send_child_keys_raw(&self.host, &self.hub, tx, sub_id, extra_children);
        }
        if let Some(waiting) = self.waiting.as_mut() {
            waiting.clear();
        }
        let previous = std::mem::take(&mut self.machines);
        for mut m in answer.machines {
            // A partial first sync cannot be resumed as a live delta: the rest
            // may be the entire peer history. Reproject that machine alone.
            let cold = pages.is_some()
                && after.is_some()
                && m.reset.is_none()
                && previous
                    .get(&m.cursor.node_id)
                    .is_some_and(|peer| !peer.synced);
            if cold && let Some(snapshot) = self.hub.answer_one(&m.cursor.node_id) {
                m = snapshot;
                if self.may_reset {
                    m.reset = Some(ResetReason::TooFarBehind);
                }
            }
            let mut extra_children = Vec::new();
            if let Some(pages) = pages.as_mut()
                && (after.is_none() || cold || m.reset.is_some() && self.may_reset)
            {
                if !m.synced && self.waiting.is_some() && m.reachable {
                    // The initial marker waits for this machine. Sending an
                    // intermediate top ten now could double the final budget.
                    m.changes.clear();
                    m.cursor.card_seq = 0;
                } else if pages.cross_machine() {
                    extra_children = pages.remote_cross_machine(
                        &m.cursor.node_id,
                        &mut m.changes,
                        m.omitted,
                        self.host.as_ref(),
                        &self.hub,
                    );
                } else {
                    pages.remote(&m.cursor.node_id, &mut m.changes);
                }
            } else if let Some(pages) = pages.as_ref() {
                let node = &m.cursor.node_id;
                let index = || {
                    let held = self.hub.answer_one(node).map(|held| held.changes);
                    let cards = held
                        .into_iter()
                        .flatten()
                        .filter_map(|change| match change {
                            CardChange::Changed(card) => Some((*card).clone()),
                            CardChange::Removed { .. } => None,
                        });
                    cards.collect()
                };
                let archived = &pages.hidden.archived;
                let with = archived.recover(Some(node), &mut m.changes, change_card, index);
                (m.changes).extend(with.into_iter().map(|c| CardChange::Changed(Arc::new(c))));
            }
            match m.reset {
                Some(reason) if self.may_reset => {
                    send_machine_reset(tx, sub_id, &m.machine, reason, m.cursor.epoch.clone());
                    for change in &m.changes {
                        send_remote_change(tx, sub_id, &m.machine, change);
                    }
                    send_child_keys_raw(&self.host, &self.hub, tx, sub_id, extra_children);
                }
                // before a cursorless subscription's first caught_up no reset may go out: a machine it already
                // holds and cannot be served starts over right after that caught_up
                Some(reason) if had_entry(&m.cursor.node_id) => {
                    self.restart_after_first
                        .insert(m.cursor.node_id.clone(), reason);
                }
                _ => {
                    // push/1 known cards of this machine's generation (only without a cursor)
                    let held: HashMap<&ThreadId, u64> = known
                        .filter(|_| after.is_none())
                        .filter(|k| {
                            k.remotes
                                .iter()
                                .any(|r| r.node_id == m.cursor.node_id && r.epoch == m.cursor.epoch)
                        })
                        .map(|k| {
                            k.cards
                                .iter()
                                .filter(|c| c.node_id.as_deref() == Some(m.cursor.node_id.as_str()))
                                .map(|c| (&c.thread_id, c.card_seq))
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut present: HashSet<&ThreadId> = HashSet::new();
                    for change in &m.changes {
                        if let CardChange::Changed(card) = change
                            && !held.is_empty()
                        {
                            present.insert(&card.id);
                            if held.get(&card.id) == Some(&card.card_seq) {
                                continue;
                            }
                        }
                        send_remote_change(tx, sub_id, &m.machine, change);
                    }
                    let mut gone: Vec<&&ThreadId> =
                        held.keys().filter(|id| !present.contains(**id)).collect();
                    gone.sort();
                    for thread_id in gone {
                        send_remote_change(
                            tx,
                            sub_id,
                            &m.machine,
                            &CardChange::Removed {
                                thread_id: (*thread_id).clone(),
                                card_seq: m.cursor.card_seq,
                            },
                        );
                    }
                    send_child_keys_raw(&self.host, &self.hub, tx, sub_id, extra_children);
                }
            }
            if let Some(waiting) = self.waiting.as_mut()
                && !m.synced
                && m.reachable
            {
                waiting.insert(m.cursor.node_id.clone());
            }
            self.machines.insert(
                m.cursor.node_id,
                RemoteMachine {
                    generation: m.cursor.epoch,
                    delivered: m.cursor.card_seq,
                    omitted: m.omitted,
                    synced: m.synced,
                },
            );
        }
    }

    /// One hub event. False: the subscription must be answered again from its cursor (a generation it was
    /// never answered for, after it missed a machine leaving).
    pub(super) fn on_event(
        &mut self,
        event: RemoteEvent,
        tx: &Tx,
        sub_id: &str,
        client: &mut CardsClient,
    ) -> bool {
        match event {
            RemoteEvent::Changes {
                machine,
                generation,
                seq,
                changes,
                synced,
                omitted,
            } => {
                let node = machine.node_id.clone();
                let may_reset = self.may_reset;
                let mut new_to_client = false;
                let m = match self.machines.entry(node.clone()) {
                    std::collections::btree_map::Entry::Occupied(e)
                        if e.get().generation == generation =>
                    {
                        e.into_mut()
                    }
                    std::collections::btree_map::Entry::Occupied(_) => return false,
                    // attached after this subscription's answer: every change of it comes through here. A client
                    // that holds a cursor has no entry for it: its reset first, then its cards, then a caught_up
                    // (lane C (a)/(b), 2026-11-30); never before a cursorless subscription's first caught_up.
                    std::collections::btree_map::Entry::Vacant(e) => {
                        if may_reset {
                            new_to_client = true;
                            client.machine_reset(tx, sub_id);
                            send_machine_reset(
                                tx,
                                sub_id,
                                &machine,
                                ResetReason::EpochChanged,
                                generation.clone(),
                            );
                        }
                        e.insert(RemoteMachine {
                            generation,
                            delivered: 0,
                            omitted: 0,
                            synced: false,
                        })
                    }
                };
                // A cold peer may arrive one card at a time. Project its first
                // complete snapshot once, through the same window as a warm hub.
                if !m.synced && client.pages.is_some() {
                    if !synced {
                        if new_to_client {
                            self.caught_up_soon();
                        }
                        return true;
                    }
                    let Some(mut answer) = self.hub.answer_one(&node) else {
                        return false;
                    };
                    if answer.cursor.epoch != m.generation {
                        return false;
                    }
                    if may_reset && !new_to_client && m.delivered > 0 {
                        client.held.flush(tx, sub_id);
                        client.whole_next = true;
                        send_machine_reset(
                            tx,
                            sub_id,
                            &machine,
                            ResetReason::EpochChanged,
                            m.generation.clone(),
                        );
                    }
                    let mut extra_children = Vec::new();
                    if let Some(pages) = &mut client.pages {
                        if pages.cross_machine() {
                            extra_children = pages.remote_cross_machine(
                                &node,
                                &mut answer.changes,
                                answer.omitted,
                                self.host.as_ref(),
                                &self.hub,
                            );
                        } else {
                            pages.remote(&node, &mut answer.changes);
                        }
                    }
                    for change in &answer.changes {
                        send_remote_change(tx, sub_id, &machine, change);
                    }
                    if !extra_children.is_empty() {
                        send_child_keys(
                            &self.host,
                            Some(&self.hub),
                            tx,
                            sub_id,
                            client,
                            extra_children,
                        );
                    }
                    m.delivered = answer.cursor.card_seq;
                } else {
                    let mut released: Vec<project_pages::ChildKey> = Vec::new();
                    for change in changes.iter() {
                        if change_seq(change) > m.delivered {
                            let visible = match change {
                                CardChange::Changed(card) => client
                                    .pages
                                    .as_ref()
                                    .is_none_or(|pages| pages.hidden.remote_refresh(&node, card)),
                                CardChange::Removed { thread_id, .. } => {
                                    if let Some(pages) = &client.pages {
                                        pages.hidden.remote_reveal(&node, thread_id);
                                    }
                                    true
                                }
                            };
                            if visible {
                                client.remote_change(tx, sub_id, &machine, change);
                            }
                            // A launcher archived, settled or removed: its hidden launched threads go out.
                            let launcher = match change {
                                CardChange::Changed(card) => {
                                    project_pages::unfolds_launched(card).then(|| card.id.as_str())
                                }
                                CardChange::Removed { thread_id, .. } => Some(thread_id.as_str()),
                            };
                            if let (Some(launcher), Some(pages)) = (launcher, &client.pages) {
                                released.extend(
                                    pages.hidden.release_for_launcher(Some(&node), launcher),
                                );
                            }
                            if let Some(pages) = &client.pages {
                                let archived = &pages.hidden.archived;
                                released.extend(archived.release_after(Some(&node), change));
                            }
                        }
                    }
                    if !released.is_empty() {
                        send_child_keys(&self.host, Some(&self.hub), tx, sub_id, client, released);
                    }
                }
                m.delivered = m.delivered.max(seq);
                let truncation_changed = m.omitted != omitted;
                m.omitted = omitted;
                let newly = synced && !m.synced;
                m.synced |= synced;
                if newly {
                    self.ready(&node, tx, sub_id, client);
                } else if new_to_client || (truncation_changed && self.waiting.is_none()) {
                    self.caught_up_soon();
                }
            }
            RemoteEvent::Reachable {
                node_id,
                reachable: false,
            } => self.ready(&node_id, tx, sub_id, client),
            RemoteEvent::Reachable { .. } => {}
            RemoteEvent::Left {
                machine,
                generation,
            } => {
                if self
                    .machines
                    .get(&machine.node_id)
                    .is_some_and(|m| m.generation == generation)
                {
                    // dropped from what this subscription holds, so a rejoin under a new generation starts from
                    // nothing (lane E condition 7)
                    self.machines.remove(&machine.node_id);
                    let mut extra_children = Vec::new();
                    if let Some(pages) = &mut client.pages {
                        if pages.cross_machine() {
                            extra_children
                                .extend(pages.hidden.release_for_departed_node(&machine.node_id));
                            extra_children.extend(pages.forget_cross_machine(
                                &machine.node_id,
                                self.host.as_ref(),
                                &self.hub,
                            ));
                        } else {
                            pages.forget(&machine.node_id);
                        }
                    }
                    let node = machine.node_id.clone();
                    if self.may_reset {
                        // then a caught_up without its entry (lane C (a), 2026-11-30)
                        client.machine_reset(tx, sub_id);
                        send_machine_reset(
                            tx,
                            sub_id,
                            &machine,
                            ResetReason::ThreadMissing,
                            generation,
                        );
                        self.caught_up_soon();
                    } else {
                        self.left_early.push((machine, generation));
                    }
                    if !extra_children.is_empty() {
                        send_child_keys(
                            &self.host,
                            Some(&self.hub),
                            tx,
                            sub_id,
                            client,
                            extra_children,
                        );
                    }
                    if let Some(waiting) = self.waiting.as_mut()
                        && waiting.remove(&node)
                        && waiting.is_empty()
                    {
                        self.caught_up(tx, sub_id, client);
                    }
                }
            }
        }
        true
    }

    /// The machine synced or became unreachable: the first caught_up stops waiting for it; after the first, a
    /// later caught_up carries its entry.
    pub(super) fn ready(&mut self, node: &str, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        match self.waiting.as_mut() {
            Some(waiting) => {
                if waiting.remove(node) && waiting.is_empty() {
                    self.caught_up(tx, sub_id, client);
                }
            }
            None => self.caught_up_soon(),
        }
    }

    /// Each machine as this subscription has been sent it, sorted by node id (the cursor of a remote-only catch-up).
    pub(super) fn delivered(&self) -> Vec<goat2_contracts::RemoteCardCursor> {
        self.machines
            .iter()
            .map(|(node, m)| goat2_contracts::RemoteCardCursor {
                node_id: node.clone(),
                epoch: m.generation.clone(),
                card_seq: m.delivered,
            })
            .collect()
    }

    /// A later caught_up within [LATER_CAUGHT_UP_EVERY] (coalesced).
    pub(super) fn caught_up_soon(&mut self) {
        self.later
            .get_or_insert_with(|| tokio::time::Instant::now() + LATER_CAUGHT_UP_EVERY);
    }

    pub(super) fn next_timer(&self) -> Option<tokio::time::Instant> {
        let first = self.waiting.is_some().then_some(self.first_deadline);
        match (first, self.later) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub(super) fn on_timer(&mut self, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        let now = tokio::time::Instant::now();
        let first_due = self.waiting.is_some() && self.first_deadline <= now;
        if first_due || self.later.is_some_and(|at| at <= now) {
            self.caught_up(tx, sub_id, client);
        }
    }

    /// `cards_caught_up` with the whole cursor: the store's local cursor and, sorted by node id, each machine's
    /// delivered seq (never behind an earlier one within a generation).
    ///
    /// Only a caught_up that is on the queue moves the client's cursor: once this subscription is behind (a frame of
    /// it was dropped over the cap or by the overflow trigger), this one would be dropped too, and a cursor the client
    /// never got would make the recovery skip the very cards that were dropped. The recovery answer then sends the
    /// caught_up (lane C flake report on the_first_caught_up_waits_for_a_slow_machine_but_local_cards_do_not).
    pub(super) fn caught_up(&mut self, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        self.caught_up_with(tx, sub_id, client, false);
    }

    /// The caught_up that ends a push/1 flush: not sent when it would repeat the client's cursor.
    pub(super) fn caught_up_from_flush(&mut self, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        self.caught_up_with(tx, sub_id, client, true);
    }

    pub(super) fn caught_up_with(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        client: &mut CardsClient,
        from_flush: bool,
    ) {
        // every card the cursor below counts goes out first (push/1 holds card frames)
        client.flush_held(tx, sub_id);
        if tx.behind() {
            return;
        }
        let Some(mut cursor) = self.local.clone() else {
            return;
        };
        client.advance_local(&mut cursor);
        // The initial deadline (or a disconnect) may precede a peer's first
        // sync. Include what is available now, bounded just like a warm hub.
        if self.waiting.is_some() && client.pages.is_some() {
            let mut extra_children = Vec::new();
            for (node, machine) in &mut self.machines {
                if !machine.synced
                    && machine.delivered == 0
                    && let Some(mut answer) = self.hub.answer_one(node)
                    && answer.cursor.epoch == machine.generation
                {
                    if let Some(pages) = &mut client.pages {
                        if pages.cross_machine() {
                            extra_children.extend(pages.remote_cross_machine(
                                node,
                                &mut answer.changes,
                                answer.omitted,
                                self.host.as_ref(),
                                &self.hub,
                            ));
                        } else {
                            pages.remote(node, &mut answer.changes);
                        }
                    }
                    for change in &answer.changes {
                        send_remote_change(tx, sub_id, &answer.machine, change);
                    }
                    machine.delivered = answer.cursor.card_seq;
                    machine.synced = answer.synced;
                    machine.omitted = answer.omitted;
                }
            }
            if !extra_children.is_empty() {
                send_child_keys_raw(&self.host, &self.hub, tx, sub_id, extra_children);
            }
        }
        // machines that left before the first caught_up and have rejoined under a new generation since: the old
        // generation's cards must go too (review of e13fc1e2575, P2 3), so they start over below
        let left_early = std::mem::take(&mut self.left_early);
        for (machine, _) in &left_early {
            if self.machines.contains_key(&machine.node_id) {
                self.restart_after_first
                    .insert(machine.node_id.clone(), ResetReason::EpochChanged);
            }
        }
        // a machine about to start over has no entry in this cursor: if the socket drops before its reset, the next
        // subscribe gets that reset first (review of 3ba00cf9701, P2 1)
        cursor.remotes = self.delivered();
        cursor
            .remotes
            .retain(|r| !self.restart_after_first.contains_key(&r.node_id));
        let first = self.waiting.is_some();
        // push/1: a later caught_up that would repeat the client's cursor is not sent
        let wire = client.delta_from(&cursor, first, from_flush);
        let pending_pages = client
            .pages
            .as_ref()
            .is_some_and(project_pages::ProjectFeed::has_pending_flush);
        let sends = !matches!(wire, Some(None)) || pending_pages;
        if sends {
            if let Some(pages) = &mut client.pages {
                pages.flush(tx, sub_id);
            }
            let (wire_cursor, delta) = match wire {
                Some(Some(moved)) => (moved, true),
                _ => (cursor.clone(), false),
            };
            send(
                tx,
                HostFrame::CardsCaughtUp {
                    remotes_truncated: goat2_mesh::remote::truncated(
                        self.machines
                            .iter()
                            .filter(|(node, _)| !self.restart_after_first.contains_key(*node))
                            .map(|(node, m)| (node.as_str(), m.omitted)),
                    ),
                    sub_id: sub_id.to_owned(),
                    cursor: wire_cursor,
                    delta,
                },
            );
            if tx.behind() {
                // dropped on the queue: the recovery answer sends it (with every card dropped before it)
                self.left_early = left_early;
                return;
            }
        }
        client.cursor = Some(cursor);
        if sends {
            client.whole_next = false;
        }
        self.waiting = None;
        self.later = None;
        self.may_reset = true;
        // machines that left before the first caught_up and are gone: their reset now, then one more caught_up
        // (lane C (a))
        for (machine, epoch) in left_early {
            if !self.machines.contains_key(&machine.node_id) {
                client.machine_reset(tx, sub_id);
                send_machine_reset(tx, sub_id, &machine, ResetReason::ThreadMissing, epoch);
                self.caught_up_soon();
            }
        }
        // a start over: the machine's reset, every card it holds (copied under the hub's lock; later changes come
        // through the receiver above that mark), then a caught_up
        for (node, reason) in std::mem::take(&mut self.restart_after_first) {
            // a machine that left again in between: its Left event reaches this subscription next (resets may go
            // out now) and drops it
            let Some(mut m) = self.hub.answer_one(&node) else {
                continue;
            };
            client.machine_reset(tx, sub_id);
            send_machine_reset(tx, sub_id, &m.machine, reason, m.cursor.epoch.clone());
            let mut extra_children = Vec::new();
            if let Some(pages) = &mut client.pages {
                if pages.cross_machine() {
                    extra_children = pages.remote_cross_machine(
                        &node,
                        &mut m.changes,
                        m.omitted,
                        self.host.as_ref(),
                        &self.hub,
                    );
                } else {
                    pages.remote(&node, &mut m.changes);
                }
            }
            for change in &m.changes {
                send_remote_change(tx, sub_id, &m.machine, change);
            }
            if !extra_children.is_empty() {
                send_child_keys(
                    &self.host,
                    Some(&self.hub),
                    tx,
                    sub_id,
                    client,
                    extra_children,
                );
            }
            self.machines.insert(
                node,
                RemoteMachine {
                    generation: m.cursor.epoch,
                    delivered: m.cursor.card_seq,
                    omitted: m.omitted,
                    synced: m.synced,
                },
            );
            self.caught_up_soon();
        }
    }
}

pub(super) async fn sleep_or_never(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// The changed card, or the id of the removed one.
fn change_card(change: &CardChange) -> Result<&goat2_contracts::ThreadCard, &ThreadId> {
    match change {
        CardChange::Changed(card) => Ok(card),
        CardChange::Removed { thread_id, .. } => Err(thread_id),
    }
}

pub(super) fn change_seq(change: &CardChange) -> u64 {
    match change {
        CardChange::Changed(card) => card.card_seq,
        CardChange::Removed { card_seq, .. } => *card_seq,
    }
}

pub(super) fn send_remote_change(
    tx: &Tx,
    sub_id: &str,
    machine: &Arc<MachineRef>,
    change: &CardChange,
) {
    match change {
        CardChange::Changed(card) => send(
            tx,
            HostFrame::CardChanged {
                sub_id: sub_id.to_owned(),
                card: Box::new((**card).clone()),
            },
        ),
        CardChange::Removed {
            thread_id,
            card_seq,
        } => send(
            tx,
            HostFrame::CardRemoved {
                machine: Some((**machine).clone()),
                sub_id: sub_id.to_owned(),
                thread_id: thread_id.clone(),
                card_seq: *card_seq,
            },
        ),
    }
}

pub(super) fn send_machine_reset(
    tx: &Tx,
    sub_id: &str,
    machine: &MachineRef,
    reason: ResetReason,
    epoch: Epoch,
) {
    send(
        tx,
        HostFrame::CardsReset {
            machine: Some(machine.clone()),
            sub_id: sub_id.to_owned(),
            reason,
            epoch,
        },
    );
}

/// Sends released or promoted hidden children across local and remote machines through `CardsClient`.
pub(super) fn send_child_keys(
    host: &Arc<dyn WsHost>,
    hub: Option<&Arc<RemoteCards>>,
    tx: &Tx,
    sub_id: &str,
    client: &mut CardsClient,
    keys: Vec<project_pages::ChildKey>,
) {
    if keys.is_empty() {
        return;
    }
    let mut local_ids = HashSet::new();
    let mut remote_by_node: BTreeMap<String, HashSet<ThreadId>> = BTreeMap::new();
    for (node, id) in keys {
        match node {
            None => {
                local_ids.insert(id);
            }
            Some(node) => {
                remote_by_node.entry(node).or_default().insert(id);
            }
        }
    }
    if !local_ids.is_empty() {
        for card in host
            .store()
            .cards()
            .into_iter()
            .filter(|c| local_ids.contains(&c.id))
        {
            let source = Arc::new(card);
            client.card_frame(tx, sub_id, host.serve_card((*source).clone()), &source);
        }
    }
    if !remote_by_node.is_empty() {
        let fallback_hub = if hub.is_none() {
            host.remote_cards()
        } else {
            None
        };
        if let Some(hub) = hub.or(fallback_hub.as_ref()) {
            for (node, ids) in remote_by_node {
                if let Some(answer) = hub.answer_one(&node) {
                    for change in &answer.changes {
                        if matches!(change, CardChange::Changed(card) if ids.contains(&card.id)) {
                            client.remote_change(tx, sub_id, &answer.machine, change);
                        }
                    }
                }
            }
        }
    }
}

/// Sends released or promoted hidden children directly on `tx` during an answer burst.
fn send_child_keys_raw(
    host: &Arc<dyn WsHost>,
    hub: &Arc<RemoteCards>,
    tx: &Tx,
    sub_id: &str,
    keys: Vec<project_pages::ChildKey>,
) {
    if keys.is_empty() {
        return;
    }
    let mut local_ids = HashSet::new();
    let mut remote_by_node: BTreeMap<String, HashSet<ThreadId>> = BTreeMap::new();
    for (node, id) in keys {
        match node {
            None => {
                local_ids.insert(id);
            }
            Some(node) => {
                remote_by_node.entry(node).or_default().insert(id);
            }
        }
    }
    if !local_ids.is_empty() {
        for card in host
            .store()
            .cards()
            .into_iter()
            .filter(|c| local_ids.contains(&c.id))
        {
            send(
                tx,
                HostFrame::CardChanged {
                    sub_id: sub_id.to_owned(),
                    card: Box::new(host.serve_card(card)),
                },
            );
        }
    }
    for (node, ids) in remote_by_node {
        if let Some(answer) = hub.answer_one(&node) {
            for change in &answer.changes {
                if matches!(change, CardChange::Changed(card) if ids.contains(&card.id)) {
                    send_remote_change(tx, sub_id, &answer.machine, change);
                }
            }
        }
    }
}
