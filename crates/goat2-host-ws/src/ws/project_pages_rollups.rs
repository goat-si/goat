//! The zero-idle cards subscription (`zero_idle_bootstrap/1`): active cards, a small window and exact group rows
//! instead of every idle thread. Beside the other cards feeds, which it leaves alone.
//!
//! Nothing here walks the stored cards: the store picks the first cards and rows from its index in one lock hold, and
//! after that only what changed is read. `Shown` names what the connection was sent, so a refresh of a thread the
//! client never saw costs no frame.

use super::*;
use goat2_contracts::{GROUP_ROLLUP_ROWS_MAX, GroupRollupSummary, ThreadCard};
use goat2_host_store::{RollupIndex, RollupRows, Rollups};
use goat2_thread_store::rollups::{activity_ms, card_is_top_level, card_is_urgent};

#[path = "project_pages_rollups_machines.rs"]
mod machines;
#[path = "project_pages_rollups_reads.rs"]
mod reads;

use machines::{Heard, Machines};
pub(super) use reads::{group_page, mark_group_read, peer_rows, serve_peer};

/// Changed rows of one machine go out at most this often.
pub(super) const ROWS_EVERY: Duration = Duration::from_millis(500);
/// Threads one step of the history scan or of the read mark queue handles, and the pause after it.
const STEP: usize = 64;
const STEP_PAUSE: Duration = Duration::from_millis(20);

/// What a zero-idle subscription asked for.
pub(super) struct ZeroIdle {
    budget: usize,
    pub(super) shown: project_pages::Hidden,
}

impl ZeroIdle {
    /// The checks serde cannot make: which fields go together. `other_answer`: the request also asks for a first
    /// answer that leaves out threads by other rules.
    pub(super) fn new(
        host: &dyn WsHost,
        sort: Option<&str>,
        other_answer: bool,
        budget: Option<u32>,
    ) -> Result<Self, &'static str> {
        if other_answer {
            return Err(
                "zeroIdleChildren cannot be combined with launch, descendant, external job or archived pages",
            );
        }
        if !matches!(sort, None | Some("updated_at")) {
            return Err("zeroIdleChildren supports only the updated_at order");
        }
        if host.store().rollups().is_none() {
            return Err("this host keeps no group rows");
        }
        Ok(Self {
            budget: budget.unwrap_or(goat2_contracts::ZERO_IDLE_BUDGET_DEFAULT) as usize,
            shown: project_pages::Hidden::shown_only(),
        })
    }
}

fn with_rollups<T>(host: &dyn WsHost, read: impl FnOnce(Rollups<'_>) -> T) -> Option<T> {
    host.store().rollups().map(read)
}

/// The rows of `machine` as its reader sees them: threads launched from the machine they run on are under a local
/// owner, whatever name the launch recorded.
fn tidy(mut rows: Vec<GroupRollupSummary>, machine: Option<&str>) -> Vec<GroupRollupSummary> {
    for row in &mut rows {
        if row.owner_node_id.is_some() && row.owner_node_id.as_deref() == machine {
            row.owner_node_id = None;
        }
    }
    rows
}

/// Adds the rows that are not there yet.
fn add_rows(rows: &mut Vec<GroupRollupSummary>, more: Vec<GroupRollupSummary>) {
    let held: HashSet<String> = rows.iter().map(|row| row.group_key.clone()).collect();
    rows.extend(
        more.into_iter()
            .filter(|row| !held.contains(&row.group_key)),
    );
}

fn rows_frame(host: &dyn WsHost, sub_id: &str, rows: RollupRows, reset: bool) -> HostFrame {
    let node = host.this_machine().map(|m| m.node_id);
    HostFrame::GroupRollups {
        sub_id: sub_id.to_owned(),
        node_id: None,
        epoch: rows.epoch,
        seq: rows.seq,
        reset,
        rows: tidy(rows.rows, node.as_deref()),
        totals: rows.totals,
        group_count: rows.group_count,
        unread_pending: rows.unread_pending,
        omitted_count: 0,
        stale: false,
    }
}

/// Local cards as clients see them, with `unread` from the store's own marks. A cold history is not scanned here: it
/// is counted as pending and resolved in the background.
fn serve_local(host: &dyn WsHost, cards: Vec<ThreadCard>) -> Vec<ThreadCard> {
    let ids: Vec<ThreadId> = cards.iter().map(|card| card.id.clone()).collect();
    let unread = with_rollups(host, |rollups| rollups.unread_of(&ids)).unwrap_or_default();
    cards
        .into_iter()
        .zip(unread)
        .map(|(card, unread)| {
            let (mut card, _) = host.serve_snapshot_card(card);
            card.unread = unread;
            card
        })
        .collect()
}

/// Look through histories nobody looked at yet, one small step at a time, until none are left. One pass per store.
fn resolve_unread(host: &Arc<dyn WsHost>) {
    let Some(claim) = with_rollups(&**host, |rollups| rollups.claim_scan()).flatten() else {
        return;
    };
    let host = host.clone();
    tokio::spawn(async move {
        loop {
            let store = host.store();
            let step = tokio::task::spawn_blocking(move || {
                store
                    .rollups()
                    .map(|rollups| rollups.resolve_unread(STEP))
                    .unwrap_or_default()
            })
            .await;
            let Ok(step) = step else {
                return;
            };
            if step.settled == 0 {
                break;
            }
            // clients were sent these as read, and the failed ones not at all
            if !step.unread.is_empty() {
                host.refresh_snapshot_cards(step.unread);
            }
            tokio::time::sleep(STEP_PAUSE).await;
        }
        drop(claim);
        // a history that came up after the last step found this pass still claimed
        if with_rollups(&*host, |rollups| rollups.has_pending()) == Some(true) {
            resolve_unread(&host);
        }
    });
}

/// Read marks a group read left for `ui-state.json`: each goes through `mark_read`, which keeps the mark there,
/// withdraws held notifications and tells older clients and linked machines. One pass per store.
pub(super) fn sync_reads(host: &Arc<dyn WsHost>) {
    let Some(claim) = with_rollups(&**host, |rollups| {
        if rollups.unsynced_reads(1).is_empty() {
            None
        } else {
            rollups.claim_sync()
        }
    })
    .flatten() else {
        return;
    };
    let host = host.clone();
    tokio::spawn(async move {
        loop {
            let batch = with_rollups(&*host, |rollups| rollups.unsynced_reads(STEP));
            let Some(batch) = batch.filter(|batch| !batch.is_empty()) else {
                break;
            };
            for (thread_id, seq) in batch {
                if with_rollups(&*host, |rollups| rollups.is_unsynced_read(&thread_id, seq))
                    != Some(true)
                {
                    continue;
                }
                let id = format!("group-read:{}:{seq}", thread_id.as_str());
                let marked = host
                    .command(ClientFrame::MarkRead {
                        req_id: id.clone(),
                        client_request_id: id,
                        thread_id: thread_id.clone(),
                        machine: None,
                        seq,
                        // A person reads a group, never an open window.
                        attended: None,
                    })
                    .await;
                if let Err(err) = marked {
                    // the store keeps the mark; the next open offers it again
                    tracing::warn!(thread = %thread_id, reason = ?err.reason, "a group read did not reach the read marks file");
                }
                with_rollups(&*host, |rollups| rollups.note_read(&thread_id, seq));
            }
            tokio::time::sleep(STEP_PAUSE).await;
        }
        drop(claim);
        // a group read that ended after the last batch found this pass still claimed
        sync_reads(&host);
    });
}

/// One live zero-idle subscription.
struct Feed {
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub_id: String,
    budget: usize,
    shown: project_pages::Hidden,
    client: CardsClient,
    seen: CardsSeen,
    /// The rollup sequence the client's local rows are complete up to.
    rows_at: u64,
    /// Threads that were sent live for the first time: the rows under them may not have been.
    owners_due: Vec<ThreadId>,
    machines: Option<Machines>,
    rows_due: Option<tokio::time::Instant>,
}

pub(super) async fn feed(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub_id: String,
    include_remote: bool,
    options: FeedOptions,
    zero: ZeroIdle,
) {
    let mut rx = host.watch_cards();
    let Some(mut rollups_rx) = with_rollups(&*host, |rollups| rollups.watch()) else {
        return;
    };
    let hub = include_remote.then(|| host.remote_cards()).flatten();
    let mut feed = Feed {
        machines: hub.map(Machines::new),
        budget: zero.budget,
        shown: zero.shown,
        client: CardsClient {
            local_management: options.local_management,
            pages: None,
            cursor: None,
            event_log_id: host.store().event_log_id(),
            bots: HashSet::new(),
            policy: options.policy,
            held: push::HeldCards::default(),
            local_sent: None,
            known: None,
            whole_next: true,
            pages_due: None,
        },
        seen: CardsSeen::from_cursor(0),
        rows_at: 0,
        owners_due: Vec::new(),
        rows_due: None,
        host,
        tx,
        sub_id,
    };
    sync_reads(&feed.host);
    rollups_rx.mark_unchanged();
    feed.answer().await;
    let _ = feed.tx.unbounded().inner.send(Outgoing {
        live: feed.tx.live.clone(),
        ..Outgoing::text(AFTER_CARDS_SENT.to_owned())
    });
    feed.tx.burst_done();
    loop {
        let mut lagged = feed.tx.behind();
        if !lagged {
            let held_until = feed.client.held.deadline;
            let rows_due = feed.rows_due;
            let waiting = rows_due.is_none();
            tokio::select! {
                update = rx.recv() => match update {
                    Ok(update) => lagged = !feed.local(update),
                    Err(broadcast::error::RecvError::Lagged(_)) => lagged = true,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                heard = Machines::next(&mut feed.machines, waiting) => match heard {
                    Heard::Cards(event) => feed.remote(event),
                    Heard::Rows => feed.rows_soon(),
                    Heard::Missed => lagged = true,
                },
                changed = rollups_rx.changed(), if waiting => {
                    if changed.is_err() { break; }
                    feed.rows_soon();
                }
                () = sleep_or_never(rows_due) => feed.rows(),
                () = sleep_or_never(held_until) => flush_push(&feed.tx, &feed.sub_id, &mut feed.client, None),
            }
        }
        if lagged {
            // Every card, row and cursor starts over; a delta would need the changes this queue dropped.
            feed.client.held.discard();
            feed.client.local_sent = None;
            feed.tx.wait_drained().await;
            rx = feed.host.watch_cards();
            if let Some(machines) = &mut feed.machines {
                machines.start_over();
            }
            let epoch = feed.host.store().index_epoch();
            send(
                &feed.tx.unbounded(),
                HostFrame::CardsReset {
                    machine: None,
                    sub_id: feed.sub_id.clone(),
                    reason: ResetReason::TooFarBehind,
                    epoch,
                },
            );
            feed.answer().await;
            feed.tx.burst_done();
        }
    }
}

impl Feed {
    fn rows_soon(&mut self) {
        self.rows_due
            .get_or_insert_with(|| tokio::time::Instant::now() + ROWS_EVERY);
    }

    /// The whole answer, at subscribe and after an overflow. It may exceed the queue's cap once, as every first
    /// answer may.
    async fn answer(&mut self) {
        let full = self.tx.unbounded();
        self.shown.forget_all_shown();
        self.owners_due.clear();
        self.rows_due = None;
        self.client.bots.clear();
        let sessions = |host: &dyn WsHost| -> Vec<ThreadId> {
            host.bots()
                .into_iter()
                .filter(|bot| bot.archived_at.is_none())
                .map(|bot| bot.session_thread_id)
                .collect()
        };
        let always = sessions(&*self.host);
        let plan = self
            .machines
            .as_mut()
            .map(|machines| machines.plan(self.budget))
            .unwrap_or_default();
        let Some(first) = with_rollups(&*self.host, |rollups| {
            rollups.first_cards(
                self.budget,
                &always,
                &plan.window_times(),
                GROUP_ROLLUP_ROWS_MAX,
            )
        }) else {
            return;
        };
        self.seen = CardsSeen::from_cursor(0);
        for card in serve_local(&*self.host, first.cards) {
            self.seen.fresh(&card.id, card.card_seq);
            self.shown.reveal(&card.id);
            send(
                &full,
                HostFrame::CardChanged {
                    sub_id: self.sub_id.clone(),
                    card: Box::new(card),
                },
            );
        }
        if let Some(machines) = &mut self.machines {
            machines.send_first(&full, &self.sub_id, &self.shown, &plan, first.outside_taken);
        }
        // Bots are loaded by restart recovery, and recovery can create their session threads.
        let _ = self.host.wait_operational().await;
        let late: Vec<ThreadId> = sessions(&*self.host)
            .into_iter()
            .filter(|id| !self.shown.is_shown(None, id))
            .collect();
        let late = with_rollups(&*self.host, |rollups| rollups.indexed_cards(&late));
        for card in serve_local(&*self.host, late.unwrap_or_default()) {
            if self.seen.fresh(&card.id, card.card_seq) {
                self.shown.reveal(&card.id);
                send(
                    &full,
                    HostFrame::CardChanged {
                        sub_id: self.sub_id.clone(),
                        card: Box::new(card),
                    },
                );
            }
        }
        // Later changes of other cards reach this feed's receiver, which was open before the read.
        self.seen.advance_floor(first.cursor.card_seq);
        send_bots(&self.host, &full, &self.sub_id, &mut self.client);
        self.rows_at = first.rows.seq;
        let pending = first.rows.unread_pending > 0;
        send(
            &full,
            rows_frame(&*self.host, &self.sub_id, first.rows, true),
        );
        if let Some(machines) = &mut self.machines {
            machines.send_first_rows(&full, &self.sub_id, &self.shown);
        }
        send(
            &full,
            HostFrame::CardPage {
                sub_id: self.sub_id.clone(),
                pages: Vec::new(),
                update: false,
                node_id: None,
            },
        );
        self.client.cursor = Some(first.cursor);
        self.client.whole_next = true;
        self.caught_up(&full);
        if pending {
            resolve_unread(&self.host);
        }
    }

    fn caught_up(&mut self, tx: &Tx) {
        self.client.flush_held(tx, &self.sub_id);
        let Some(mut cursor) = self.client.cursor.clone() else {
            return;
        };
        self.client.advance_local(&mut cursor);
        cursor.remotes = self
            .machines
            .as_ref()
            .map(Machines::cursors)
            .unwrap_or_default();
        send(
            tx,
            HostFrame::CardsCaughtUp {
                remotes_truncated: Vec::new(),
                sub_id: self.sub_id.clone(),
                cursor: cursor.clone(),
                delta: false,
                event_log_id: self.host.store().event_log_id(),
            },
        );
        self.client.cursor = Some(cursor);
    }

    /// One update of this host. False: the feed must answer again.
    fn local(&mut self, update: CardUpdate) -> bool {
        match update {
            CardUpdate::Changed(card) => {
                if self.seen.fresh(&card.id, card.card_seq) {
                    if !self.shown.is_shown(None, &card.id) {
                        self.shown.reveal(&card.id);
                        self.owners_due.push(card.id.clone());
                        self.rows_soon();
                    }
                    self.client.local_live(card.card_seq);
                    let served = self.host.serve_card((*card).clone());
                    self.client
                        .card_frame(&self.tx, &self.sub_id, served, &card);
                }
            }
            update @ (CardUpdate::Refreshed(_) | CardUpdate::RefreshedMany(_)) => {
                for card in update.cards() {
                    if !self.seen.has(&card.id, card.card_seq) {
                        continue;
                    }
                    let served = self.host.serve_card((**card).clone());
                    let shown = self.shown.is_shown(None, &card.id);
                    if shown || card_is_urgent(&served) {
                        if !shown {
                            self.shown.reveal(&card.id);
                            self.owners_due.push(card.id.clone());
                            self.rows_soon();
                        }
                        self.client.card_frame(&self.tx, &self.sub_id, served, card);
                    }
                }
            }
            CardUpdate::Removed {
                thread_id,
                card_seq,
            } => {
                if self.seen.fresh(&thread_id, card_seq) {
                    let was_shown = self.shown.forget_shown(None, &thread_id);
                    self.client.local_live(card_seq);
                    self.client.held.forget(&(None, thread_id.clone()));
                    self.client.flush_held(&self.tx, &self.sub_id);
                    // a bulk deletion can be thousands of threads the client was never sent
                    if was_shown {
                        send(
                            &self.tx,
                            HostFrame::CardRemoved {
                                machine: None,
                                sub_id: self.sub_id.clone(),
                                thread_id,
                                card_seq,
                            },
                        );
                    }
                }
            }
            CardUpdate::Reset(_) => return false,
            update => bot_update(&self.host, &self.tx, &self.sub_id, &mut self.client, update),
        }
        true
    }

    fn remote(&mut self, event: RemoteEvent) {
        let Some(machines) = &mut self.machines else {
            return;
        };
        let taken = machines.on_event(event, &self.tx, &self.sub_id, &mut self.client, &self.shown);
        if taken.rows {
            self.rows_soon();
        }
        if taken.caught_up {
            let tx = self.tx.clone();
            self.caught_up(&tx);
        }
    }

    /// The rows that changed since the last frame, one bounded frame per machine.
    fn rows(&mut self) {
        self.rows_due = None;
        let mut owners = std::mem::take(&mut self.owners_due);
        let read = with_rollups(&*self.host, |rollups| {
            let mut rows = rollups.rows_since(self.rows_at, GROUP_ROLLUP_ROWS_MAX);
            // an owner has one row at most; those that do not fit wait for the next frame
            let room = GROUP_ROLLUP_ROWS_MAX.saturating_sub(rows.rows.len());
            self.owners_due = owners.split_off(owners.len().min(room));
            let owned = rollups.owner_rows(&owners);
            add_rows(&mut rows.rows, owned.rows);
            (rows, owned.seq)
        });
        let mut more = !self.owners_due.is_empty();
        if let Some((mut rows, head)) = read {
            // a log that was rewritten or recovered while the host runs
            if rows.unread_pending > 0 {
                resolve_unread(&self.host);
            }
            more |= rows.seq < head;
            self.rows_at = rows.seq;
            // The rows are as of now, also when more follow. A client ignores a frame older than one it has, and a
            // group page may have told it of now already.
            rows.seq = head;
            if !rows.rows.is_empty() {
                send(&self.tx, rows_frame(&*self.host, &self.sub_id, rows, false));
            }
        }
        if let Some(machines) = &mut self.machines {
            more |= machines.send_rows(&self.tx, &self.sub_id);
        }
        if more {
            self.rows_soon();
        }
    }
}
