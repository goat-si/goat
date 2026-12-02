//! Local and remote thread card subscriptions, cursor resume, and overflow triggers.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crate::api::{CardUpdate, WsHost};
use goat2_contracts::{BotId, CardCursor, Epoch, HostFrame, MachineRef, ResetReason, ThreadId};
use goat2_mesh::{
    cards::CardChange,
    remote::{RemoteCards, RemoteEvent},
};
use tokio::sync::broadcast;

use super::framing::{AFTER_CARDS_SENT, Outgoing, Tx, send};

/// Which card each thread was last sent at, for one cards subscription.
///
/// Each card is judged against its own thread's last one, never against the newest card of any
/// thread. That rule dates from when live cards could arrive out of cardSeq order (a global
/// high-water mark dropped thread X's card 9 after Y's card 10; lane D, Part 1 demo criterion 2).
/// Live cards now arrive in cardSeq order (core::card_forward); the rule stays, and it also
/// drops a live card the store answer already covered. The cursor handed to the client is the
/// store's ([cards_answer]).
#[derive(Debug, Default)]
pub(super) struct CardsSeen {
    /// Cards at or below this are covered: while the store answer goes out, the client's resume
    /// cursor (its cache has them); after it, the answer's own cursor ([cards_answer]): the
    /// answer holds every change up to that cursor, a deletion included. A live card at or below
    /// it was numbered before the answer's read and only arrived late (the card relay runs
    /// behind the store); sent after cards_caught_up it would bring back a thread the answer
    /// already showed deleted.
    floor: u64,
    by_thread: HashMap<ThreadId, u64>,
}

impl CardsSeen {
    pub(super) fn from_cursor(floor: u64) -> Self {
        Self {
            floor,
            by_thread: HashMap::new(),
        }
    }

    /// The subscriber already has this card version (a [CardUpdate::Refreshed] re-send of it).
    pub(super) fn has(&self, thread: &ThreadId, card_seq: u64) -> bool {
        card_seq
            <= self
                .by_thread
                .get(thread)
                .copied()
                .unwrap_or(0)
                .max(self.floor)
    }

    /// True when this card (or removal) is newer than what the thread was last sent at.
    pub(super) fn fresh(&mut self, thread: &ThreadId, card_seq: u64) -> bool {
        let seen = self
            .by_thread
            .get(thread)
            .copied()
            .unwrap_or(0)
            .max(self.floor);
        if card_seq <= seen {
            return false;
        }
        self.by_thread.insert(thread.clone(), card_seq);
        true
    }
}

pub(super) async fn cards(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub_id: String,
    after: Option<CardCursor>,
    // Some: the subscription asked for remote cards; the first caught_up's longest wait for them
    include_remote: Option<Duration>,
) {
    let full = tx.unbounded();
    let mut rx = host.watch_cards();
    // Only a subscription that asked for remote cards gets them; any other takes exactly the local path
    // below, frame for frame (lane E condition 5).
    let mut remote = include_remote.and_then(|wait| {
        host.remote_cards()
            .map(|hub| RemoteSide::new(hub, after.is_some(), wait))
    });
    let mut client = CardsClient {
        cursor: after,
        bots: HashSet::new(),
    };
    let mut seen = cards_answer(&host, &full, &sub_id, &mut client, remote.as_mut());
    // The writer calls cards_caught_up once these frames are on the socket (P5-S backfill). A peer stream's writer
    // (ws/peer.rs) skips this marker: a peer's cards never start the UI backfill.
    let _ = full.inner.send(Outgoing {
        live: full.live.clone(),
        ..Outgoing::text(AFTER_CARDS_SENT.to_owned())
    });
    tx.burst_done();
    loop {
        // Dropped over the cap, or the card feed overflowed this receiver: once the client has
        // read the queue down, it gets the answer for its own cursor, as a new subscription with
        // that cursor would (PRD perf.md #14 invariant 6). cards_reset only when the store
        // answers one for that cursor, never because of the overflow itself.
        let mut lagged = tx.behind();
        let mut remote_lag = false;
        if !lagged {
            let next_timer = remote.as_ref().and_then(RemoteSide::next_timer);
            let local = match remote.as_mut() {
                None => Some(rx.recv().await),
                // Unbiased: a steady local flood must not starve the remote receiver into its catch-up path
                // (lane E P3 on 24168a6ca0). Order between sources is free; each source keeps its own.
                Some(r) => tokio::select! {
                    local = rx.recv() => Some(local),
                    event = r.rx.recv() => {
                        remote_lag = match event {
                            Ok(event) => !r.on_event(event, &tx, &sub_id, &mut client),
                            Err(broadcast::error::RecvError::Lagged(_)) => true,
                            // the hub lives as long as this side holds it
                            Err(broadcast::error::RecvError::Closed) => false,
                        };
                        None
                    }
                    () = sleep_or_never(next_timer) => {
                        r.on_timer(&tx, &sub_id, &mut client);
                        None
                    }
                },
            };
            match local {
                None => {}
                Some(Ok(CardUpdate::Changed(card))) if seen.fresh(&card.id, card.card_seq) => {
                    send(
                        &tx,
                        HostFrame::CardChanged {
                            sub_id: sub_id.clone(),
                            card: Box::new(host.serve_card((*card).clone())),
                        },
                    );
                }
                // The same card with host-derived state changed (unread after mark_read, fenced
                // after a failed log write): re-sent once the subscriber has this version, never
                // ahead of it.
                Some(Ok(CardUpdate::Refreshed(card))) if seen.has(&card.id, card.card_seq) => {
                    send(
                        &tx,
                        HostFrame::CardChanged {
                            sub_id: sub_id.clone(),
                            card: Box::new(host.serve_card((*card).clone())),
                        },
                    );
                }
                Some(Ok(CardUpdate::Removed {
                    thread_id,
                    card_seq,
                })) if seen.fresh(&thread_id, card_seq) => {
                    send(
                        &tx,
                        HostFrame::CardRemoved {
                            machine: None,
                            sub_id: sub_id.clone(),
                            thread_id,
                            card_seq,
                        },
                    );
                }
                Some(Ok(CardUpdate::BotChanged(bot))) => {
                    client.bots.insert(bot.bot_id.clone());
                    send(
                        &tx,
                        HostFrame::BotChanged {
                            sub_id: sub_id.clone(),
                            bot: Box::new((*bot).clone()),
                        },
                    );
                }
                Some(Ok(CardUpdate::BotRemoved { bot_id })) => {
                    send(
                        &tx,
                        HostFrame::BotRemoved {
                            sub_id: sub_id.clone(),
                            bot_id: bot_id.clone(),
                        },
                    );
                    // Queued unless this subscription is dropping (the first drop makes every
                    // later frame drop too); a dropped removal is sent again by the answer.
                    if !tx.behind() {
                        client.bots.remove(&bot_id);
                    }
                }
                // The host's card relay fell behind the store across a deletion and missed cards:
                // answer the client's cursor again, as after an overflow (the store decides
                // whether that is a cards_reset).
                Some(Ok(CardUpdate::Reset(_))) => lagged = true,
                Some(Ok(_)) => {}
                Some(Err(broadcast::error::RecvError::Lagged(_))) => lagged = true,
                Some(Err(broadcast::error::RecvError::Closed)) => break,
            }
        }
        if lagged {
            tx.wait_drained().await;
            // A fresh receiver: the old one may have overflowed again while the queue drained,
            // which would send a second answer right after this one.
            rx = host.watch_cards();
            if let Some(r) = remote.as_mut() {
                r.rx = r.hub.subscribe();
            }
            seen = cards_answer(&host, &full, &sub_id, &mut client, remote.as_mut());
            tx.burst_done();
        } else if remote_lag && let Some(r) = remote.as_mut() {
            // Behind on the remote source only (its receiver lagged, or a generation this subscription was never
            // answered for): answer the remote side from what this subscription already sent of each machine (its
            // delivered marks: nothing was dropped on the socket, so nothing is sent twice and no machine's seq goes
            // back), then a caught_up with the same local cursor. The local side is not read again (lane E P2 on
            // 24168a6ca0; review of 25fac5f8ee1, P1).
            r.rx = r.hub.subscribe();
            // also before a cursorless subscription's first caught_up (review of e13fc1e2575, P2 2): the local part
            // is then the last answer's, which only the remote side reads here
            let after = client
                .cursor
                .clone()
                .or_else(|| r.local.clone())
                .map(|mut cursor| {
                    cursor.remotes = r.delivered();
                    cursor
                });
            r.answer(&full, &sub_id, after.as_ref());
            if r.waiting.as_ref().is_none_or(|w| w.is_empty()) {
                r.caught_up(&full, &sub_id, &mut client);
            }
            tx.burst_done();
        }
    }
}

/// The first `cards_caught_up` of a cursorless `includeRemote` subscription waits at most this long from
/// subscribe for the reachable machines that have not synced yet; then they count as caught up with what the
/// host holds of them (lane E condition 2, lane C's CardsCaughtUp rule). Local cards never wait.
/// A later `cards_caught_up` (a machine synced after the first one went out) is sent at most this often.
const LATER_CAUGHT_UP_EVERY: Duration = Duration::from_millis(50);

/// One machine as an `includeRemote` subscription has been sent it.
struct RemoteMachine {
    generation: Epoch,
    /// Every change of this generation at or below this seq was sent or covered by an answer. A machine's
    /// changes arrive in its seq order (one feed per machine publishes in apply order), so one mark per machine
    /// is the freshness rule: card identity is (machine, threadId), and a remote seq is never judged against a
    /// local one or another machine's.
    delivered: u64,
    omitted: u64,
    synced: bool,
}

/// What a cards subscription with `includeRemote` holds for the remote machines (R-D S8; lane E's conditions
/// on the remote-card design, 2026-11-30). The hub's lock is taken only inside its own calls, which copy and
/// release; frames are sent after.
struct RemoteSide {
    hub: Arc<RemoteCards>,
    rx: broadcast::Receiver<RemoteEvent>,
    machines: BTreeMap<String, RemoteMachine>,
    /// The store's cursor from the last answer (the local part of every `cards_caught_up`).
    local: Option<CardCursor>,
    /// Machine-scoped resets may go out: the subscription sent a cursor, or its first caught_up went out.
    may_reset: bool,
    /// Some until the first caught_up of a cursorless subscription went out: the machines it still waits for.
    waiting: Option<HashSet<String>>,
    first_deadline: tokio::time::Instant,
    /// Machines that left before that first caught_up; their reset follows it (never before it).
    left_early: Vec<(Arc<MachineRef>, Epoch)>,
    /// Machines to start over right after that first caught_up (reset, every card, a caught_up): one that rejoined
    /// under a new generation, or whose entry could not be served, before it (review of e13fc1e2575, P2 2 and 3).
    restart_after_first: BTreeMap<String, ResetReason>,
    later: Option<tokio::time::Instant>,
}

impl RemoteSide {
    fn new(hub: Arc<RemoteCards>, has_cursor: bool, first_wait: Duration) -> Self {
        let rx = hub.subscribe();
        Self {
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

    /// The remote part of an answer for the client's cursor: per machine a machine-scoped reset when its entry
    /// cannot be served, then what changed after it (one range read per machine, copied under the hub's lock).
    fn answer(&mut self, tx: &Tx, sub_id: &str, after: Option<&CardCursor>) {
        let answer = self.hub.answer(after.map(|c| c.remotes.as_slice()));
        let had_entry =
            |node: &str| after.is_some_and(|c| c.remotes.iter().any(|r| r.node_id == node));
        for (machine, epoch) in answer.gone {
            if self.may_reset {
                send_machine_reset(tx, sub_id, &machine, ResetReason::ThreadMissing, epoch);
            } else {
                self.left_early.push((machine, epoch));
            }
        }
        if let Some(waiting) = self.waiting.as_mut() {
            waiting.clear();
        }
        self.machines.clear();
        for m in answer.machines {
            match m.reset {
                Some(reason) if self.may_reset => {
                    send_machine_reset(tx, sub_id, &m.machine, reason, m.cursor.epoch.clone());
                    for change in &m.changes {
                        send_remote_change(tx, sub_id, &m.machine, change);
                    }
                }
                // before a cursorless subscription's first caught_up no reset may go out: a machine it already
                // holds and cannot be served starts over right after that caught_up
                Some(reason) if had_entry(&m.cursor.node_id) => {
                    self.restart_after_first
                        .insert(m.cursor.node_id.clone(), reason);
                }
                _ => {
                    for change in &m.changes {
                        send_remote_change(tx, sub_id, &m.machine, change);
                    }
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
    fn on_event(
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
                for change in changes.iter() {
                    if change_seq(change) > m.delivered {
                        send_remote_change(tx, sub_id, &machine, change);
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
                    let node = machine.node_id.clone();
                    if self.may_reset {
                        // then a caught_up without its entry (lane C (a), 2026-11-30)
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
    fn ready(&mut self, node: &str, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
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
    fn delivered(&self) -> Vec<goat2_contracts::RemoteCardCursor> {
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
    fn caught_up_soon(&mut self) {
        self.later
            .get_or_insert_with(|| tokio::time::Instant::now() + LATER_CAUGHT_UP_EVERY);
    }

    fn next_timer(&self) -> Option<tokio::time::Instant> {
        let first = self.waiting.is_some().then_some(self.first_deadline);
        match (first, self.later) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn on_timer(&mut self, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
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
    fn caught_up(&mut self, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        if tx.behind() {
            return;
        }
        let Some(mut cursor) = self.local.clone() else {
            return;
        };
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
                cursor: cursor.clone(),
            },
        );
        if tx.behind() {
            // dropped on the queue: the recovery answer sends it (with every card dropped before it)
            self.left_early = left_early;
            return;
        }
        client.cursor = Some(cursor);
        self.waiting = None;
        self.later = None;
        self.may_reset = true;
        // machines that left before the first caught_up and are gone: their reset now, then one more caught_up
        // (lane C (a))
        for (machine, epoch) in left_early {
            if !self.machines.contains_key(&machine.node_id) {
                send_machine_reset(tx, sub_id, &machine, ResetReason::ThreadMissing, epoch);
                self.caught_up_soon();
            }
        }
        // a start over: the machine's reset, every card it holds (copied under the hub's lock; later changes come
        // through the receiver above that mark), then a caught_up
        for (node, reason) in std::mem::take(&mut self.restart_after_first) {
            // a machine that left again in between: its Left event reaches this subscription next (resets may go
            // out now) and drops it
            let Some(m) = self.hub.answer_one(&node) else {
                continue;
            };
            send_machine_reset(tx, sub_id, &m.machine, reason, m.cursor.epoch.clone());
            for change in &m.changes {
                send_remote_change(tx, sub_id, &m.machine, change);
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

async fn sleep_or_never(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn change_seq(change: &CardChange) -> u64 {
    match change {
        CardChange::Changed(card) => card.card_seq,
        CardChange::Removed { card_seq, .. } => *card_seq,
    }
}

fn send_remote_change(tx: &Tx, sub_id: &str, machine: &Arc<MachineRef>, change: &CardChange) {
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

fn send_machine_reset(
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

/// The test-only overflow trigger (R-D S10; lane D's mesh-30 phase 2 cannot make a browser stop reading a socket).
/// Off unless the host's mesh test switch is on (a debug build with `GOAT2_MESH_TEST=1`); then every cards
/// subscription registers its drop flag, and [trigger] marks each live one behind, as a full queue would: its frames
/// drop until the client has read the queue down, then it catches up in place from its cursor (taking effect at the
/// subscription's next card change).
/// The test-only overflow trigger of one host (lane D's POST /debug/overflow, behind the mesh test switch): every
/// live cards subscription of that host is marked behind, so it catches up in place from its client's cursor. Per
/// host, never process-wide, so one host's trigger cannot reach another's subscriptions (two hosts in one test
/// process raced each other this way).
#[derive(Default)]
pub struct OverflowTrigger {
    subs: std::sync::Mutex<Vec<std::sync::Weak<AtomicBool>>>,
}

impl OverflowTrigger {
    pub(super) fn register(&self, tx: &Tx) {
        if let Some(flag) = &tx.dropped {
            let mut subs = self.subs.lock().unwrap_or_else(|p| p.into_inner());
            subs.retain(|w| w.strong_count() > 0);
            subs.push(Arc::downgrade(flag));
        }
    }

    /// Mark every live cards subscription of this host behind; returns how many.
    pub fn trigger(&self) -> usize {
        let mut subs = self.subs.lock().unwrap_or_else(|p| p.into_inner());
        subs.retain(|w| w.strong_count() > 0);
        subs.iter()
            .filter_map(std::sync::Weak::upgrade)
            .map(|flag| flag.store(true, Ordering::SeqCst))
            .count()
    }
}

/// What a cards subscription has told its client, as far as a later answer needs it.
struct CardsClient {
    /// The cursor of the last `cards_caught_up` sent: the client's resume cursor (live frames do
    /// not move it). `None` until the first answer of a subscription without a cursor.
    cursor: Option<CardCursor>,
    /// Bots the client may still show: every bot sent, less the removals that were queued.
    bots: HashSet<BotId>,
}

/// The answer for the client's cursor: what a new subscription gets, and what a subscription gets
/// once its client has read the queue down after an overflow (PRD perf.md #14 invariant 6). One
/// function, so a reconnect and an overflow recovery always answer the same cursor the same way.
///
/// The store's cursor contract decides: the cards changed after the cursor, or (another epoch, a
/// cursor past the end, or one from before a deletion: no tombstones in Part 1) every card plus
/// `cards_reset`. Then `bot_removed` for bots the client may still show that are gone (bots have no
/// cursor), every bot, and `cards_caught_up` with the store's cursor, which becomes the client's.
/// `tx` is the whole-burst sender: like the first snapshot, the answer may exceed the cap once.
fn cards_answer(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: &str,
    client: &mut CardsClient,
    mut remote: Option<&mut RemoteSide>,
) -> CardsSeen {
    let read = host.store().cards_after(client.cursor.as_ref());
    let mut seen = CardsSeen::from_cursor(match (&read.reset, &client.cursor) {
        (None, Some(cursor)) => cursor.card_seq,
        _ => 0,
    });
    if let (Some(reason), Some(_)) = (read.reset, &client.cursor) {
        send(
            tx,
            HostFrame::CardsReset {
                machine: None,
                sub_id: sub_id.to_owned(),
                reason,
                epoch: read.cursor.epoch.clone(),
            },
        );
    }
    for card in read.cards {
        if seen.fresh(&card.id, card.card_seq) {
            send(
                tx,
                HostFrame::CardChanged {
                    sub_id: sub_id.to_owned(),
                    card: Box::new(host.serve_card(card)),
                },
            );
        }
    }
    // The store answers only cards changed after the cursor. A fenced thread's card at or below
    // it is in the client's cache without its fence (a fence moves no cardSeq): send it now, same
    // cardSeq, the client replaces it. Also after an overflow, where a Refreshed may have dropped.
    let store = host.store();
    for id in host.overlaid_threads() {
        if !seen.by_thread.contains_key(&id)
            && let Some(card) = store.card(&id)
            && seen.has(&card.id, card.card_seq)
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
    if let Some(r) = remote.as_deref_mut() {
        r.answer(tx, sub_id, client.cursor.as_ref());
    }
    let bots = host.bots();
    let current: HashSet<BotId> = bots.iter().map(|bot| bot.bot_id.clone()).collect();
    let mut gone: Vec<BotId> = client.bots.difference(&current).cloned().collect();
    gone.sort();
    for bot_id in gone {
        send(
            tx,
            HostFrame::BotRemoved {
                sub_id: sub_id.to_owned(),
                bot_id,
            },
        );
    }
    for bot in bots {
        send(
            tx,
            HostFrame::BotChanged {
                sub_id: sub_id.to_owned(),
                bot: Box::new(bot),
            },
        );
    }
    // The store's cursor, read under its lock: the answer covers every change up to it, a
    // deletion included. The newest card's seq would sit below a later deletion, and every
    // answer for that cursor would be a reset.
    // Local cards at or below the store's cursor are covered by this answer (CardsSeen::floor);
    // remote cards keep their own positions (RemoteSide).
    seen.floor = seen.floor.max(read.cursor.card_seq);
    client.bots = current;
    match remote {
        None => {
            send(
                tx,
                HostFrame::CardsCaughtUp {
                    remotes_truncated: Vec::new(),
                    sub_id: sub_id.to_owned(),
                    cursor: read.cursor.clone(),
                },
            );
            client.cursor = Some(read.cursor);
        }
        Some(r) => {
            r.local = Some(read.cursor);
            if r.waiting.as_ref().is_none_or(|w| w.is_empty()) {
                r.caught_up(tx, sub_id, client);
            }
        }
    }
    seen
}
