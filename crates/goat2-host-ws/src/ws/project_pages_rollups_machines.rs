//! The linked machines of a zero-idle subscription: their active cards, their share of the window and their rows.

use super::*;
use goat2_mesh::rollups::MachineRows;
use std::cmp::Reverse;
use std::sync::atomic::{AtomicU64, Ordering};

/// `seq` of the counts this host makes for machines that report none. A client ignores a frame with a lower one than it
/// has, also while its next subscription starts beside the last, so all subscriptions share it.
static COUNTED_SEQ: AtomicU64 = AtomicU64::new(0);

/// One machine as this subscription was sent it.
struct View {
    machine: Arc<MachineRef>,
    generation: Epoch,
    /// Every change at or below this was sent or left out on purpose.
    delivered: u64,
    /// The newest update among the machine's cards when it was sent: a later one is news to the client, an earlier
    /// one is the projection filling itself up again.
    newest: i64,
    /// Where the next read of the machine's own rows goes on.
    rows_at: u64,
    stale: bool,
    /// Rows counted from the held cards, for a machine that reports none: as last sent.
    counted: HashMap<String, GroupRollupSummary>,
    counted_due: bool,
    /// How many of its threads those counts missed, as last sent.
    omitted: u64,
    /// Threads that were sent for the first time since the last rows: the rows under them may not have been.
    owners_due: Vec<ThreadId>,
}

pub(super) struct Machines {
    hub: Arc<RemoteCards>,
    rx: broadcast::Receiver<RemoteEvent>,
    rows_rx: tokio::sync::watch::Receiver<u64>,
    views: BTreeMap<String, View>,
}

/// What the machines hold at the first answer, and which idle cards of theirs may take a place in the window.
#[derive(Default)]
pub(super) struct Plan {
    machines: Vec<goat2_mesh::remote::MachineAnswer>,
    /// Newest first: (update time, node, thread).
    window: Vec<(i64, String, ThreadId)>,
}

impl Plan {
    pub(super) fn window_times(&self) -> Vec<i64> {
        self.window.iter().map(|(ms, _, _)| *ms).collect()
    }
}

/// What handling an event leaves to do.
#[derive(Default)]
pub(super) struct Taken {
    pub(super) rows: bool,
    pub(super) caught_up: bool,
}

/// What a wait on the machines ended with.
pub(super) enum Heard {
    Cards(RemoteEvent),
    Rows,
    /// Some card events were missed.
    Missed,
}

fn changed(change: &CardChange) -> Option<&Arc<ThreadCard>> {
    match change {
        CardChange::Changed(card) => Some(card),
        CardChange::Removed { .. } => None,
    }
}

fn newest(changes: &[CardChange]) -> i64 {
    changes
        .iter()
        .filter_map(changed)
        .map(|card| activity_ms(&card.updated_at))
        .max()
        .unwrap_or(0)
}

impl Machines {
    pub(super) fn new(hub: Arc<RemoteCards>) -> Self {
        Self {
            rx: hub.subscribe(),
            rows_rx: hub.watch_rollups(),
            hub,
            views: BTreeMap::new(),
        }
    }

    pub(super) fn start_over(&mut self) {
        self.rx = self.hub.subscribe();
        self.views.clear();
    }

    /// The hub's next card event or, when `rows` is set, a change of its group rows. One wait for both, because each
    /// needs its receiver mutably. Never resolves without machines.
    pub(super) async fn next(machines: &mut Option<Self>, rows: bool) -> Heard {
        let Some(Self { rx, rows_rx, .. }) = machines else {
            return std::future::pending().await;
        };
        tokio::select! {
            event = rx.recv() => match event {
                Ok(event) => Heard::Cards(event),
                Err(broadcast::error::RecvError::Lagged(_)) => Heard::Missed,
                Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
            },
            Ok(()) = rows_rx.changed(), if rows => Heard::Rows,
        }
    }

    pub(super) fn cursors(&self) -> Vec<goat2_contracts::RemoteCardCursor> {
        self.views
            .iter()
            .map(|(node, view)| goat2_contracts::RemoteCardCursor {
                node_id: node.clone(),
                epoch: view.generation.clone(),
                card_seq: view.delivered,
            })
            .collect()
    }

    /// Reads the machines that sent their cards already. One that has not joins with its first complete set.
    pub(super) fn plan(&mut self, budget: usize) -> Plan {
        let machines: Vec<_> = self
            .hub
            .answer(None)
            .machines
            .into_iter()
            .filter(|m| m.synced)
            .collect();
        let mut window = Vec::new();
        for m in &machines {
            let node = &m.cursor.node_id;
            let cards: HashMap<&ThreadId, &Arc<ThreadCard>> = m
                .changes
                .iter()
                .filter_map(changed)
                .map(|card| (&card.id, card))
                .collect();
            let mut owners = HashSet::new();
            for card in cards.values().filter(|card| card_is_urgent(card)) {
                let owner = goat2_thread_store::rollups::local_owner(card);
                if let Some(owner) = owner.and_then(|id| cards.get(&id))
                    && owner.archived_at.is_none()
                    && !card_is_urgent(owner)
                    && owners.insert(&owner.id)
                {
                    // the owner of an active thread goes before every recent one
                    window.push((i64::MAX, node.clone(), owner.id.clone()));
                }
            }
            window.extend(
                cards
                    .values()
                    .filter(|card| {
                        card.archived_at.is_none()
                            && card_is_top_level(card)
                            && !card_is_urgent(card)
                            && !owners.contains(&card.id)
                    })
                    .map(|card| (activity_ms(&card.updated_at), node.clone(), card.id.clone())),
            );
        }
        window.sort_unstable_by(|a, b| (Reverse(a.0), &a.1, &a.2).cmp(&(Reverse(b.0), &b.1, &b.2)));
        window.truncate(budget);
        Plan { machines, window }
    }

    pub(super) fn send_first(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        shown: &project_pages::Hidden,
        plan: &Plan,
        taken: usize,
    ) {
        let window: HashSet<(&str, &ThreadId)> = plan
            .window
            .iter()
            .take(taken)
            .map(|(_, node, id)| (node.as_str(), id))
            .collect();
        for m in &plan.machines {
            let node = m.cursor.node_id.as_str();
            for change in &m.changes {
                if let Some(card) = changed(change)
                    && (card_is_urgent(card) || window.contains(&(node, &card.id)))
                {
                    shown.show(Some(node), &card.id);
                    send_remote_change(tx, sub_id, &m.machine, change);
                }
            }
            self.views.insert(node.to_owned(), View::of(m));
        }
    }

    /// The first rows of every machine that was sent its cards.
    pub(super) fn send_first_rows(&mut self, tx: &Tx, sub_id: &str, shown: &project_pages::Hidden) {
        for (node, view) in &mut self.views {
            view.send_first_rows(&self.hub, node, tx, sub_id, shown);
        }
    }

    /// The rows that changed since they were sent. True: more are waiting.
    pub(super) fn send_rows(&mut self, tx: &Tx, sub_id: &str) -> bool {
        self.rows_rx.mark_unchanged();
        let mut more = false;
        for (node, view) in &mut self.views {
            more |= view.send_rows(&self.hub, node, tx, sub_id);
        }
        more
    }

    pub(super) fn on_event(
        &mut self,
        event: RemoteEvent,
        tx: &Tx,
        sub_id: &str,
        client: &mut CardsClient,
        shown: &project_pages::Hidden,
    ) -> Taken {
        let mut taken = Taken::default();
        match event {
            RemoteEvent::Changes {
                machine,
                generation,
                changes,
                synced,
                ..
            } => {
                let node = machine.node_id.clone();
                let Some(view) = self
                    .views
                    .get_mut(&node)
                    .filter(|view| view.generation == generation)
                else {
                    // a machine this subscription holds nothing of: whole, once its first set is complete
                    if synced && let Some(answer) = self.hub.answer_one(&node) {
                        self.join(answer, tx, sub_id, client, shown);
                        taken.caught_up = true;
                    }
                    return taken;
                };
                for change in changes.iter() {
                    if change_seq(change) <= view.delivered {
                        continue;
                    }
                    view.delivered = change_seq(change);
                    match change {
                        CardChange::Changed(card) => {
                            let ms = activity_ms(&card.updated_at);
                            let new = ms > view.newest && card_is_top_level(card);
                            view.newest = view.newest.max(ms);
                            let was_shown = shown.is_shown(Some(&node), &card.id);
                            if new || card_is_urgent(card) || was_shown {
                                if !was_shown {
                                    shown.show(Some(&node), &card.id);
                                    view.owners_due.push(card.id.clone());
                                }
                                client.remote_change(tx, sub_id, &machine, change);
                            }
                        }
                        CardChange::Removed { thread_id, .. } => {
                            if self.hub.leaves_out(&node, thread_id) {
                                // only the hub staying under its cap: the thread is still there
                                if shown.is_shown(Some(&node), thread_id) {
                                    self.hub.watch_threads(&node, [thread_id.clone()]);
                                }
                            } else if shown.forget_shown(Some(&node), thread_id) {
                                client.remote_change(tx, sub_id, &machine, change);
                            }
                        }
                    }
                }
                view.counted_due = true;
                taken.rows = true;
            }
            RemoteEvent::Watched {
                machine,
                generation,
                changes,
            } => {
                let node = machine.node_id.as_str();
                if self
                    .views
                    .get(node)
                    .is_none_or(|view| view.generation != generation)
                {
                    return taken;
                }
                for change in changes.iter() {
                    let send = match change {
                        CardChange::Changed(card) => shown.is_shown(Some(node), &card.id),
                        CardChange::Removed { thread_id, .. } => {
                            shown.forget_shown(Some(node), thread_id)
                        }
                    };
                    if send {
                        client.remote_change(tx, sub_id, &machine, change);
                    }
                }
            }
            RemoteEvent::Reachable { node_id, .. } => {
                if let Some(view) = self.views.get_mut(&node_id) {
                    view.counted_due = true;
                }
                taken.rows = true;
            }
            RemoteEvent::Left {
                machine,
                generation,
            } => {
                if self.views.remove(&machine.node_id).is_some() {
                    shown.forget_machine(&machine.node_id);
                    client.machine_reset(tx, sub_id);
                    send_machine_reset(
                        tx,
                        sub_id,
                        &machine,
                        ResetReason::ThreadMissing,
                        generation,
                        None,
                    );
                    taken.caught_up = true;
                }
            }
        }
        taken
    }

    /// A machine that was not in the last answer, or started over: its reset, its active cards and its rows. The
    /// window was given out before it came.
    fn join(
        &mut self,
        answer: goat2_mesh::remote::MachineAnswer,
        tx: &Tx,
        sub_id: &str,
        client: &mut CardsClient,
        shown: &project_pages::Hidden,
    ) {
        let node = answer.cursor.node_id.clone();
        shown.forget_machine(&node);
        client.machine_reset(tx, sub_id);
        send_machine_reset(
            tx,
            sub_id,
            &answer.machine,
            ResetReason::EpochChanged,
            answer.cursor.epoch.clone(),
            None,
        );
        for change in &answer.changes {
            if let Some(card) = changed(change)
                && card_is_urgent(card)
            {
                shown.show(Some(&node), &card.id);
                send_remote_change(tx, sub_id, &answer.machine, change);
            }
        }
        let mut view = View::of(&answer);
        view.send_first_rows(&self.hub, &node, tx, sub_id, shown);
        self.views.insert(node, view);
    }
}

impl View {
    fn of(m: &goat2_mesh::remote::MachineAnswer) -> Self {
        Self {
            machine: m.machine.clone(),
            generation: m.cursor.epoch.clone(),
            delivered: m.cursor.card_seq,
            newest: newest(&m.changes),
            rows_at: 0,
            stale: false,
            counted: HashMap::new(),
            counted_due: false,
            omitted: 0,
            owners_due: Vec::new(),
        }
    }

    fn frame(&mut self, node: &str, sub_id: &str, rows: MachineRows) -> HostFrame {
        self.rows_at = rows.at;
        self.stale = rows.stale;
        HostFrame::GroupRollups {
            sub_id: sub_id.to_owned(),
            node_id: Some(node.to_owned()),
            epoch: rows.epoch,
            seq: rows.seq,
            reset: rows.reset,
            rows: tidy(rows.rows, Some(node)),
            totals: rows.totals,
            group_count: rows.group_count,
            unread_pending: rows.unread_pending,
            omitted_count: 0,
            stale: rows.stale,
        }
    }

    fn send_first_rows(
        &mut self,
        hub: &RemoteCards,
        node: &str,
        tx: &Tx,
        sub_id: &str,
        shown: &project_pages::Hidden,
    ) {
        match hub.first_rollups(node, &shown.shown_on(node), GROUP_ROLLUP_ROWS_MAX) {
            Some(rows) => {
                let frame = self.frame(node, sub_id, rows);
                send(tx, frame);
            }
            None => self.send_counted(hub, node, tx, sub_id, true),
        }
    }

    fn send_rows(&mut self, hub: &RemoteCards, node: &str, tx: &Tx, sub_id: &str) -> bool {
        let Some(mut rows) = hub.rollups(node, self.rows_at, GROUP_ROLLUP_ROWS_MAX) else {
            self.owners_due.clear();
            // it reported rows before and runs an older build now: its held cards are counted from here on
            let reset = std::mem::take(&mut self.rows_at) > 0;
            if std::mem::take(&mut self.counted_due) || reset {
                self.send_counted(hub, node, tx, sub_id, reset);
            }
            return false;
        };
        // the machine began to report its own rows: what this host counted goes
        let reset = rows.reset || !std::mem::take(&mut self.counted).is_empty();
        let mut full = rows.rows.len() >= GROUP_ROLLUP_ROWS_MAX;
        let room = GROUP_ROLLUP_ROWS_MAX.saturating_sub(rows.rows.len());
        if room > 0 && !self.owners_due.is_empty() {
            // an owner has one row at most; those that do not fit wait for the next frame
            let later = self.owners_due.split_off(self.owners_due.len().min(room));
            let owners = std::mem::replace(&mut self.owners_due, later);
            full |= !self.owners_due.is_empty();
            add_rows(&mut rows.rows, hub.owner_rollups(node, &owners));
        }
        if rows.rows.is_empty() && !reset && rows.stale == self.stale && rows.at == self.rows_at {
            return false;
        }
        let frame = self.frame(node, sub_id, MachineRows { reset, ..rows });
        send(tx, frame);
        full
    }

    /// Rows of a machine that reports none itself, counted from the cards this host holds of it.
    fn send_counted(&mut self, hub: &RemoteCards, node: &str, tx: &Tx, sub_id: &str, reset: bool) {
        let Some(answer) = hub.answer_one(node) else {
            return;
        };
        let mut index = RollupIndex::default();
        for card in answer.changes.iter().filter_map(changed) {
            index.put_served(card);
        }
        let all = index.first_rows(&self.generation, std::iter::empty(), usize::MAX);
        let same = |a: &GroupRollupSummary, b: &GroupRollupSummary| {
            a.counts() == b.counts() && a.owner_missing == b.owner_missing
        };
        let now: HashMap<String, GroupRollupSummary> = all
            .rows
            .into_iter()
            .map(|row| (row.group_key.clone(), row))
            .collect();
        let mut rows: Vec<GroupRollupSummary> = now
            .values()
            .filter(|row| {
                reset
                    || self
                        .counted
                        .get(&row.group_key)
                        .is_none_or(|before| !same(before, row))
            })
            .cloned()
            .collect();
        if !reset {
            rows.extend(
                self.counted
                    .values()
                    .filter(|row| !now.contains_key(&row.group_key))
                    .map(|row| GroupRollupSummary {
                        total: 0,
                        running: 0,
                        needs_you: 0,
                        failed_unread: 0,
                        unread: 0,
                        ..row.clone()
                    }),
            );
            if rows.is_empty() && self.stale == !answer.reachable && self.omitted == answer.omitted
            {
                return;
            }
        }
        rows.sort_unstable_by(|a, b| a.group_key.cmp(&b.group_key));
        self.counted = now;
        self.stale = !answer.reachable;
        self.omitted = answer.omitted;
        let seq = COUNTED_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        let mut reset = reset;
        let omitted_count = u32::try_from(answer.omitted).unwrap_or(u32::MAX);
        // held cards are at most a few thousand, so these are few frames
        let mut left = tidy(rows, Some(node));
        loop {
            let rest = left.split_off(left.len().min(GROUP_ROLLUP_ROWS_MAX));
            send(
                tx,
                HostFrame::GroupRollups {
                    sub_id: sub_id.to_owned(),
                    node_id: Some(self.machine.node_id.clone()),
                    epoch: self.generation.clone(),
                    seq,
                    reset: std::mem::take(&mut reset),
                    rows: left,
                    totals: all.totals,
                    group_count: all.group_count,
                    unread_pending: 0,
                    omitted_count,
                    stale: self.stale,
                },
            );
            left = rest;
            if left.is_empty() {
                break;
            }
        }
    }
}
