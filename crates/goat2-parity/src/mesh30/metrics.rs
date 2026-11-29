//! What the fake host saw and sent, per connection and per phase (GET /metrics).
//!
//! Every count comes from one timestamped event log, so a phase's counts are the events between
//! its `at` and the next phase's `at`: the runner and the spec attribute the same windows.

use std::collections::HashMap;

use goat2_contracts::{CardCursor, ResetReason, ThreadCursor};
use serde::{Deserialize, Serialize};

/// Events kept; past it new events are counted in `eventsDropped` only.
pub const MAX_EVENTS: usize = 2_000_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EventKind {
    Connect,
    Close {
        reason: String,
    },
    SubscribeCards {
        sub_id: String,
        after: Option<CardCursor>,
        answer: String,
        reset_reason: Option<ResetReason>,
    },
    SubscribeThread {
        sub_id: String,
        thread_id: String,
        after: Option<ThreadCursor>,
    },
    /// Any other `subscribe_*` frame (projects, settings, providers, inbox, terminal, ...).
    SubscribeOther {
        frame: String,
        sub_id: Option<String>,
    },
    Unsubscribe {
        sub_id: String,
    },
    /// A cards subscription overflowed (POST /overflow, its queue cap, or a lagging receiver).
    OverflowRequested {
        sub_id: String,
        trigger: String,
    },
    /// The in-place catch-up for an overflow was written and flushed to the socket.
    CatchUp {
        sub_id: String,
        after: Option<CardCursor>,
        /// The cursor of the catch-up's own `cards_caught_up`.
        cursor: CardCursor,
        /// Every card the catch-up sent, with the cardSeq it carried.
        cards: Vec<CardChange>,
        /// Frames in the one push that carried it (cards, plus `cards_caught_up`, plus a reset).
        frames: u64,
        reset_reason: Option<ResetReason>,
        /// `control` (POST /overflow), `queue cap` or `lagged`.
        trigger: String,
    },
    /// A push dropped unsent by an overflow.
    Discarded {
        frames: u64,
        cards: u64,
    },
    /// A `cards_caught_up` with this cursor was written to the subscription's socket.
    CaughtUpDelivered {
        sub_id: String,
        cursor: CardCursor,
    },
    /// The world snapshot a catch-up was answered from, logged under the world lock (so its
    /// cursor is the last card change logged before it).
    CatchUpSnapshot {
        sub_id: String,
        cursor: CardCursor,
    },
    /// One push written and flushed to the socket.
    Sent {
        frames: u64,
        cards: u64,
        resets: u64,
        /// A push of live churn (card changes as they happen), not a subscribe answer or catch-up.
        live: bool,
    },
    /// One machine reported its share of changed cards.
    ChurnTick {
        /// Each card it changed, with the cardSeq the change gave it.
        changes: Vec<CardChange>,
    },
    /// The host published one batch window to the subscriptions.
    BatchPublished {
        cards: u64,
        /// From the window's first change to its publication, ms.
        window_ms: f64,
    },
    Control {
        action: String,
        closed: usize,
    },
}

/// A card and the cardSeq it carried (a change, or a card a catch-up sent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardChange {
    pub id: String,
    pub seq: u64,
}

/// One entry of the host's event log. The log travels in GET /metrics, so the gate can rebuild
/// every count from it and refuse a report whose summaries say anything else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub at: f64,
    pub conn: Option<u64>,
    pub kind: EventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhaseMark {
    pub name: String,
    /// Start of the phase (the caller's `at`, else the time the host got the mark), ms since 1970.
    pub at: f64,
    pub received_at: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub subscribe_cards: u64,
    /// subscribe_cards sent without a cursor (`after: null`).
    pub subscribe_cards_without_cursor: u64,
    pub subscribe_cards_full: u64,
    pub subscribe_cards_resume: u64,
    pub subscribe_cards_reset: u64,
    pub subscribe_thread: u64,
    /// subscribe_thread for a thread this connection already had subscribed (not unsubscribed since).
    pub subscribe_thread_repeat: u64,
    /// Every other `subscribe_*` frame.
    pub subscribe_other: u64,
    /// In-place catch-ups after an overflow, the cards they carried, the largest one, and how
    /// many of them were answered with `cards_reset`.
    pub catch_ups: u64,
    pub catch_up_cards: u64,
    pub catch_up_largest: u64,
    pub catch_up_resets: u64,
    /// Catch-ups whose starting cursor is not the last cursor delivered to that subscription on
    /// that connection (it must be: the client resumes from what it got).
    pub catch_up_cursor_mismatches: u64,
    /// Catch-ups that did not send exactly the cards changed since their starting cursor (each
    /// once, at its latest cardSeq), or that were not one push of their own.
    pub catch_up_content_mismatches: u64,
    pub catch_up_unbatched: u64,
    /// Overflows, and those that no later delivered catch-up of the same subscription answered.
    pub overflow_requests: u64,
    pub overflow_unanswered: u64,
    /// The most cards in one written push that carried `cards_reset`.
    pub reset_push_largest: u64,
    /// Frames an overflow dropped unsent.
    pub frames_discarded: u64,
    pub cards_reset: u64,
    pub frames_sent: u64,
    pub cards_sent: u64,
    pub pushes: u64,
    /// Machine reports and the cards they changed; batches published and the cards in them; live
    /// churn pushes written to sockets and their cards (subscribe answers and catch-ups excluded).
    pub churn_ticks: u64,
    pub churn_cards: u64,
    pub batches: u64,
    pub batched_cards: u64,
    pub live_pushes: u64,
    pub live_cards: u64,
    pub connects: u64,
    pub closes: u64,
    pub controls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhaseReport {
    pub name: String,
    pub at: f64,
    pub received_at: f64,
    /// Start of the next phase, or null for the last one.
    pub until: Option<f64>,
    /// Whether churn was on when the phase began (the last "churn on"/"churn off" before it).
    pub churn_on_at_start: bool,
    /// Cards written to each connection in the phase as live churn or an overflow catch-up
    /// (connection id -> cards); the gate requires the churn floor on every connection that held
    /// a cards subscription through the whole phase.
    pub delivered_by_connection: std::collections::BTreeMap<u64, u64>,
    #[serde(flatten)]
    pub counts: Counts,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeCardsRecord {
    pub at: f64,
    pub phase: Option<String>,
    pub sub_id: String,
    pub after: Option<CardCursor>,
    pub answer: String,
    pub reset_reason: Option<ResetReason>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeThreadRecord {
    pub at: f64,
    pub phase: Option<String>,
    pub sub_id: String,
    pub thread_id: String,
    pub after: Option<ThreadCursor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeOtherRecord {
    pub at: f64,
    pub phase: Option<String>,
    pub frame: String,
    pub sub_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpRecord {
    pub at: f64,
    pub phase: Option<String>,
    pub sub_id: String,
    pub after: Option<CardCursor>,
    pub cards: u64,
    pub reset_reason: Option<ResetReason>,
    pub trigger: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionReport {
    pub id: u64,
    pub connected_at: f64,
    pub phase_at_connect: Option<String>,
    pub closed_at: Option<f64>,
    pub close_reason: Option<String>,
    pub subscribe_cards: Vec<SubscribeCardsRecord>,
    pub subscribe_thread: Vec<SubscribeThreadRecord>,
    pub subscribe_other: Vec<SubscribeOtherRecord>,
    pub catch_ups: Vec<CatchUpRecord>,
    pub frames_sent: u64,
    pub cards_sent: u64,
    pub cards_reset_sent: u64,
    pub pushes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlRecord {
    pub at: f64,
    pub action: String,
    pub phase: Option<String>,
    pub connections_closed: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorldReport {
    pub machines: usize,
    pub cards: usize,
    pub projects: usize,
    pub needs_you_cards: usize,
    pub epoch: String,
    pub epoch_changes: u32,
    pub card_seq: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChurnReport {
    /// The current state, as the last "churn on"/"churn off" in the log says.
    pub on: bool,
    /// Configuration: a machine reports every `every_ms`, `cards_per_period` cards per period
    /// over all machines, batch window `batch_ms`.
    pub every_ms: u64,
    pub batch_ms: u64,
    pub cards_per_period: usize,
    /// From the event log: machine reports (one machine changing its share of cards).
    pub ticks: u64,
    pub cards_changed: u64,
    /// From the event log: batches the host published (one per closed window).
    pub batches: u64,
    pub batched_cards: u64,
    pub largest_batch: u64,
    /// From the event log: the median time from a window's first change to its publication.
    pub batch_window_median_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsReport {
    pub started_at: f64,
    pub now: f64,
    pub ready: bool,
    pub world: WorldReport,
    pub churn: ChurnReport,
    pub current_phase: Option<String>,
    /// Events before the first phase mark.
    pub unmarked: Counts,
    pub phases: Vec<PhaseReport>,
    pub totals: Counts,
    pub connections: Vec<ConnectionReport>,
    pub controls: Vec<ControlRecord>,
    pub events_dropped: u64,
    /// The event log and the phase marks every count above comes from.
    pub events: Vec<Event>,
    pub marks: Vec<PhaseMark>,
}

#[derive(Debug, Default)]
pub struct Metrics {
    events: Vec<Event>,
    phases: Vec<PhaseMark>,
    events_dropped: u64,
    pub churn: ChurnReport,
}

impl Metrics {
    /// A log as the host kept it, for rebuilding its report (the marks are sorted as the host
    /// sorts them).
    pub fn from_log(
        events: Vec<Event>,
        marks: Vec<PhaseMark>,
        events_dropped: u64,
        churn: ChurnReport,
    ) -> Self {
        let mut m = Self {
            events,
            phases: Vec::new(),
            events_dropped,
            churn,
        };
        for mark in marks {
            m.mark_phase(mark.name, mark.at, mark.received_at);
        }
        m
    }

    pub fn record(&mut self, at: f64, conn: Option<u64>, kind: EventKind) {
        if self.events.len() >= MAX_EVENTS {
            self.events_dropped += 1;
            return;
        }
        self.events.push(Event { at, conn, kind });
    }

    /// The churn report: configuration as the host was started, every count and the current
    /// state from the event log (nothing the log can give is taken from elsewhere).
    fn churn_from_log(&self, switches: &[(f64, bool)]) -> ChurnReport {
        let mut c = ChurnReport {
            on: switches.last().is_some_and(|(_, on)| *on),
            every_ms: self.churn.every_ms,
            batch_ms: self.churn.batch_ms,
            cards_per_period: self.churn.cards_per_period,
            ..ChurnReport::default()
        };
        let mut windows = Vec::new();
        for ev in &self.events {
            match &ev.kind {
                EventKind::ChurnTick { changes } => {
                    c.ticks += 1;
                    c.cards_changed += changes.len() as u64;
                }
                EventKind::BatchPublished { cards, window_ms } => {
                    c.batches += 1;
                    c.batched_cards += cards;
                    c.largest_batch = c.largest_batch.max(*cards);
                    windows.push(*window_ms);
                }
                _ => {}
            }
        }
        windows.sort_by(f64::total_cmp);
        c.batch_window_median_ms = windows.get(windows.len() / 2).copied().unwrap_or(0.0);
        c
    }

    /// Mark a phase from `at` on; phases are kept in `at` order.
    pub fn mark_phase(&mut self, name: String, at: f64, received_at: f64) {
        let pos = self.phases.partition_point(|p| p.at <= at);
        self.phases.insert(
            pos,
            PhaseMark {
                name,
                at,
                received_at,
            },
        );
    }

    pub fn phases(&self) -> &[PhaseMark] {
        &self.phases
    }

    /// The phase that covers `at` (the last mark at or before it).
    pub fn phase_index_at(&self, at: f64) -> Option<usize> {
        self.phases.partition_point(|p| p.at <= at).checked_sub(1)
    }

    pub fn phase_at(&self, at: f64) -> Option<String> {
        self.phase_index_at(at).map(|i| self.phases[i].name.clone())
    }

    pub fn report(
        &self,
        started_at: f64,
        now: f64,
        ready: bool,
        world: WorldReport,
    ) -> MetricsReport {
        let mut unmarked = Counts::default();
        let mut per_phase = vec![Counts::default(); self.phases.len()];
        let mut delivered = vec![std::collections::BTreeMap::<u64, u64>::new(); self.phases.len()];
        let mut totals = Counts::default();
        let mut conns: std::collections::BTreeMap<u64, ConnectionReport> = Default::default();
        // Per connection: thread subscriptions still open (subId -> threadId).
        let mut open_threads: HashMap<u64, HashMap<String, String>> = HashMap::new();
        // Overflow requests not yet answered by a delivered catch-up: (conn, subId) -> phase.
        let mut pending: HashMap<(u64, String), Option<usize>> = HashMap::new();
        // The last cards_caught_up cursor delivered per (connection, subId).
        let mut delivered_cursor: HashMap<(u64, String), CardCursor> = HashMap::new();
        // Card changes since the last epoch change, in log order (cardSeq restarts per epoch).
        let mut changes_since_epoch: Vec<&CardChange> = Vec::new();
        // The previous event on each connection (a catch-up must follow its own push).
        let mut previous_on_conn: HashMap<u64, &EventKind> = HashMap::new();
        // The snapshot each pending catch-up was answered from: (conn, subId) -> (cursor, the
        // cursor was the last logged change when it was taken).
        let mut snapshots: HashMap<(u64, String), (CardCursor, bool)> = HashMap::new();
        let mut controls = Vec::new();
        for ev in &self.events {
            let phase_index = self.phase_index_at(ev.at);
            let phase = phase_index.map(|i| self.phases[i].name.clone());
            let mut repeat = false;
            let mut cursor_mismatch = false;
            let mut content_mismatch = false;
            let mut unbatched = false;
            match &ev.kind {
                EventKind::ChurnTick { changes } => changes_since_epoch.extend(changes),
                EventKind::Control { action, .. } if action == "epoch" => {
                    changes_since_epoch.clear()
                }
                _ => {}
            }
            if let Some(id) = ev.conn {
                match &ev.kind {
                    EventKind::CatchUpSnapshot { sub_id, cursor } => {
                        let logged_up_to = changes_since_epoch
                            .last()
                            .map_or(world.cards as u64, |c| c.seq);
                        snapshots.insert(
                            (id, sub_id.clone()),
                            (cursor.clone(), cursor.card_seq == logged_up_to),
                        );
                    }
                    EventKind::OverflowRequested { sub_id, .. } => {
                        pending.entry((id, sub_id.clone())).or_insert(phase_index);
                    }
                    EventKind::CatchUp {
                        sub_id,
                        after,
                        cursor,
                        cards,
                        frames,
                        reset_reason,
                        ..
                    } => {
                        pending.remove(&(id, sub_id.clone()));
                        cursor_mismatch =
                            delivered_cursor.get(&(id, sub_id.clone())) != after.as_ref();
                        content_mismatch = !catch_up_content_ok(
                            after.as_ref(),
                            cursor,
                            cards,
                            reset_reason.is_some(),
                            &changes_since_epoch,
                            world.cards,
                        );
                        // It answers from the snapshot taken for it, and that snapshot held every
                        // change logged by then (a lagging cursor would skip changes).
                        content_mismatch |= !matches!(
                            snapshots.remove(&(id, sub_id.clone())),
                            Some((snapshot, true)) if snapshot == *cursor
                        );
                        // One push: the frames it counted, and the push written just before it on
                        // this connection carried exactly those frames and cards.
                        let resets = u64::from(reset_reason.is_some());
                        unbatched = *frames != cards.len() as u64 + 1 + resets
                            || !matches!(
                                previous_on_conn.get(&id),
                                Some(EventKind::Sent { frames: f, cards: c, resets: r, live: false })
                                    if *f == *frames && *c == cards.len() as u64 && *r == resets
                            );
                    }
                    EventKind::CaughtUpDelivered { sub_id, cursor } => {
                        delivered_cursor.insert((id, sub_id.clone()), cursor.clone());
                    }
                    EventKind::SubscribeCards { sub_id, .. } => {
                        // A new subscription under the same id starts with nothing delivered.
                        delivered_cursor.remove(&(id, sub_id.clone()));
                    }
                    EventKind::SubscribeThread {
                        sub_id, thread_id, ..
                    } => {
                        let open = open_threads.entry(id).or_default();
                        repeat = open.values().any(|t| t == thread_id);
                        open.insert(sub_id.clone(), thread_id.clone());
                    }
                    EventKind::Unsubscribe { sub_id } => {
                        if let Some(open) = open_threads.get_mut(&id) {
                            open.remove(sub_id);
                        }
                    }
                    _ => {}
                }
            }
            for counts in [
                match phase_index {
                    Some(i) => &mut per_phase[i],
                    None => &mut unmarked,
                },
                &mut totals,
            ] {
                count(counts, &ev.kind, repeat);
                if cursor_mismatch {
                    counts.catch_up_cursor_mismatches += 1;
                }
                if content_mismatch {
                    counts.catch_up_content_mismatches += 1;
                }
                if unbatched {
                    counts.catch_up_unbatched += 1;
                }
            }
            if let Some(id) = ev.conn {
                previous_on_conn.insert(id, &ev.kind);
            }
            if let (Some(i), Some(id)) = (phase_index, ev.conn) {
                let cards = match &ev.kind {
                    EventKind::Sent {
                        cards, live: true, ..
                    } => *cards,
                    EventKind::CatchUp { cards, .. } => cards.len() as u64,
                    _ => 0,
                };
                if cards > 0 {
                    *delivered[i].entry(id).or_default() += cards;
                }
            }
            if let (Some(id), EventKind::Connect) = (ev.conn, &ev.kind) {
                conns.insert(
                    id,
                    ConnectionReport {
                        id,
                        connected_at: ev.at,
                        phase_at_connect: phase.clone(),
                        closed_at: None,
                        close_reason: None,
                        subscribe_cards: Vec::new(),
                        subscribe_thread: Vec::new(),
                        subscribe_other: Vec::new(),
                        catch_ups: Vec::new(),
                        frames_sent: 0,
                        cards_sent: 0,
                        cards_reset_sent: 0,
                        pushes: 0,
                    },
                );
            }
            if let EventKind::Control { action, closed } = &ev.kind {
                controls.push(ControlRecord {
                    at: ev.at,
                    action: action.clone(),
                    phase: phase.clone(),
                    connections_closed: *closed,
                });
            }
            let Some(conn) = ev.conn.and_then(|id| conns.get_mut(&id)) else {
                continue;
            };
            match &ev.kind {
                EventKind::Connect
                | EventKind::Control { .. }
                | EventKind::Unsubscribe { .. }
                | EventKind::Discarded { .. }
                | EventKind::OverflowRequested { .. }
                | EventKind::ChurnTick { .. }
                | EventKind::BatchPublished { .. }
                | EventKind::CaughtUpDelivered { .. }
                | EventKind::CatchUpSnapshot { .. } => {}
                EventKind::CatchUp {
                    sub_id,
                    after,
                    cards,
                    reset_reason,
                    trigger,
                    ..
                } => conn.catch_ups.push(CatchUpRecord {
                    at: ev.at,
                    phase,
                    sub_id: sub_id.clone(),
                    after: after.clone(),
                    cards: cards.len() as u64,
                    reset_reason: *reset_reason,
                    trigger: trigger.clone(),
                }),
                EventKind::SubscribeOther { frame, sub_id } => {
                    conn.subscribe_other.push(SubscribeOtherRecord {
                        at: ev.at,
                        phase,
                        frame: frame.clone(),
                        sub_id: sub_id.clone(),
                    })
                }
                EventKind::Close { reason } => {
                    conn.closed_at = Some(ev.at);
                    conn.close_reason = Some(reason.clone());
                }
                EventKind::SubscribeCards {
                    sub_id,
                    after,
                    answer,
                    reset_reason,
                } => conn.subscribe_cards.push(SubscribeCardsRecord {
                    at: ev.at,
                    phase,
                    sub_id: sub_id.clone(),
                    after: after.clone(),
                    answer: answer.clone(),
                    reset_reason: *reset_reason,
                }),
                EventKind::SubscribeThread {
                    sub_id,
                    thread_id,
                    after,
                } => conn.subscribe_thread.push(SubscribeThreadRecord {
                    at: ev.at,
                    phase,
                    sub_id: sub_id.clone(),
                    thread_id: thread_id.clone(),
                    after: after.clone(),
                }),
                EventKind::Sent {
                    frames,
                    cards,
                    resets,
                    ..
                } => {
                    conn.frames_sent += frames;
                    conn.cards_sent += cards;
                    conn.cards_reset_sent += resets;
                    conn.pushes += 1;
                }
            }
        }
        for phase_index in pending.into_values() {
            match phase_index {
                Some(i) => per_phase[i].overflow_unanswered += 1,
                None => unmarked.overflow_unanswered += 1,
            }
            totals.overflow_unanswered += 1;
        }
        // Churn on/off as recorded (the host records its starting state first).
        let churn_switches: Vec<(f64, bool)> = self
            .events
            .iter()
            .filter_map(|ev| match &ev.kind {
                EventKind::Control { action, .. } if action == "churn on" => Some((ev.at, true)),
                EventKind::Control { action, .. } if action == "churn off" => Some((ev.at, false)),
                _ => None,
            })
            .collect();
        let churn_on_at = |at: f64| {
            churn_switches
                .iter()
                .take_while(|(t, _)| *t <= at)
                .last()
                .is_some_and(|(_, on)| *on)
        };
        let phases = self
            .phases
            .iter()
            .zip(per_phase)
            .enumerate()
            .map(|(i, (mark, counts))| PhaseReport {
                name: mark.name.clone(),
                at: mark.at,
                received_at: mark.received_at,
                until: self.phases.get(i + 1).map(|next| next.at),
                churn_on_at_start: churn_on_at(mark.at),
                delivered_by_connection: std::mem::take(&mut delivered[i]),
                counts,
            })
            .collect();
        MetricsReport {
            started_at,
            now,
            ready,
            world,
            churn: self.churn_from_log(&churn_switches),
            current_phase: self.phase_at(now),
            unmarked,
            phases,
            totals,
            connections: conns.into_values().collect(),
            controls,
            events_dropped: self.events_dropped,
            events: self.events.clone(),
            marks: self.phases.clone(),
        }
    }
}

/// Whether a catch-up sent exactly what it owed. From a cursor: every card changed after it, up
/// to the catch-up's own cursor, once each, at the latest cardSeq it had by then; from nothing:
/// every card once. Its own cursor cannot be ahead of the changes logged so far. A reset (another
/// epoch) is judged by the reset rules instead, but still sends each card once.
fn catch_up_content_ok(
    after: Option<&CardCursor>,
    cursor: &CardCursor,
    cards: &[CardChange],
    reset: bool,
    changes: &[&CardChange],
    world_cards: usize,
) -> bool {
    let mut sent: HashMap<&str, u64> = HashMap::new();
    for c in cards {
        if sent.insert(c.id.as_str(), c.seq).is_some() {
            return false;
        }
    }
    if reset {
        // Another epoch: every card, once.
        return sent.len() == world_cards;
    }
    let logged_up_to = changes.last().map_or(world_cards as u64, |c| c.seq);
    if cursor.card_seq > logged_up_to || sent.values().any(|s| *s > cursor.card_seq) {
        return false;
    }
    match after {
        None => sent.len() == world_cards,
        Some(a) => {
            if a.epoch != cursor.epoch {
                return false;
            }
            let mut expected: HashMap<&str, u64> = HashMap::new();
            for c in changes
                .iter()
                .filter(|c| c.seq > a.card_seq && c.seq <= cursor.card_seq)
            {
                let seq = expected.entry(c.id.as_str()).or_insert(0);
                *seq = (*seq).max(c.seq);
            }
            expected == sent
        }
    }
}

fn count(counts: &mut Counts, kind: &EventKind, thread_repeat: bool) {
    match kind {
        EventKind::Connect => counts.connects += 1,
        EventKind::Close { .. } => counts.closes += 1,
        EventKind::SubscribeCards { after, answer, .. } => {
            counts.subscribe_cards += 1;
            if after.is_none() {
                counts.subscribe_cards_without_cursor += 1;
            }
            match answer.as_str() {
                "full" => counts.subscribe_cards_full += 1,
                "resume" => counts.subscribe_cards_resume += 1,
                _ => counts.subscribe_cards_reset += 1,
            }
        }
        EventKind::SubscribeThread { .. } => {
            counts.subscribe_thread += 1;
            if thread_repeat {
                counts.subscribe_thread_repeat += 1;
            }
        }
        EventKind::SubscribeOther { .. } => counts.subscribe_other += 1,
        EventKind::Unsubscribe { .. } => {}
        EventKind::CatchUp {
            cards,
            reset_reason,
            ..
        } => {
            counts.catch_ups += 1;
            counts.catch_up_cards += cards.len() as u64;
            counts.catch_up_largest = counts.catch_up_largest.max(cards.len() as u64);
            if reset_reason.is_some() {
                counts.catch_up_resets += 1;
            }
        }
        EventKind::Discarded { frames, .. } => counts.frames_discarded += frames,
        EventKind::CaughtUpDelivered { .. } => {}
        EventKind::CatchUpSnapshot { .. } => {}
        EventKind::OverflowRequested { .. } => counts.overflow_requests += 1,
        EventKind::ChurnTick { changes } => {
            counts.churn_ticks += 1;
            counts.churn_cards += changes.len() as u64;
        }
        EventKind::BatchPublished { cards, .. } => {
            counts.batches += 1;
            counts.batched_cards += cards;
        }
        EventKind::Sent {
            frames,
            cards,
            resets,
            live,
        } => {
            counts.frames_sent += frames;
            counts.cards_sent += cards;
            counts.cards_reset += resets;
            counts.pushes += 1;
            if *live {
                counts.live_pushes += 1;
                counts.live_cards += cards;
            }
            if *resets > 0 {
                counts.reset_push_largest = counts.reset_push_largest.max(*cards);
            }
        }
        EventKind::Control { action, .. } => counts.controls.push(action.clone()),
    }
}

/// Milliseconds since 1970 (UTC).
pub fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// RFC 3339 UTC with milliseconds, e.g. `2026-11-29T12:00:00.000Z`.
pub fn rfc3339_ms(ms: f64) -> String {
    let total_ms = ms.max(0.0) as u64;
    let secs = total_ms / 1000;
    let millis = total_ms % 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}
