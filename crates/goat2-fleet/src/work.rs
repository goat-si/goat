//! This machine's work counters for the fleet feed (lane C's FleetMachineWork, R-C3): threads running and threads
//! that need the person, in total and per provider instance. Kept by the host from card changes, one thread at a
//! time, so the fleet feed never walks every thread (PRD perf.md #14). Each thread counts once and attention wins over
//! running (v1 fleetThreadStates, packages/client-runtime/src/state/fleet.ts:116 @916b5ccc1b2); attention is the inbox
//! rule (openAsks + openResends > 0), running a live run.
//!
//! P1 (3-plane fleet sync, owner 2026-12-08): the same pass keeps the authoritative [ThreadCounters] (completed,
//! completed unread, failed, total), so a UI reads counts from the host and never counts the cards it holds. Every
//! transition is one step of a monotonic `counterSeq` within the store's epoch: a thread that stops running and
//! finishes moves `{running: -1, completed: +1}` in one step. [WorkCounter::reset] rebuilds from the store's cards
//! and moves the seq only when the counts differ (drift repaired, never a spurious step).

use std::collections::{BTreeMap, HashMap};

use goat2_contracts::{
    Epoch, FleetAgentWork, FleetMachineWork, LatestRunOutcome, ThreadCard, ThreadCounters,
    ThreadStatus,
};

/// Most agent rows sent (lane C's bound).
pub const MAX_AGENTS: usize = 32;

/// What one thread adds to the counters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadWork {
    pub instance_id: String,
    pub attention: bool,
}

/// A card's share: None when it neither runs nor needs the person. A fenced card (C5-3: the host
/// stopped writing the thread after a failed log write) does neither: its run and requests are gone
/// until the host restarts, whatever its last written status says.
pub fn thread_work(card: &ThreadCard) -> Option<ThreadWork> {
    if card.fenced.is_some() {
        return None;
    }
    let attention = card.open_asks + card.open_resends.unwrap_or(0) > 0;
    let running = card.status == ThreadStatus::Running;
    (attention || running).then(|| ThreadWork {
        instance_id: card.engine.provider_instance_id.as_str().to_owned(),
        attention,
    })
}

/// Which counters one thread is in (P1). `work` is its running/attention share ([thread_work]); the finished
/// buckets follow [ThreadCounters]' rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadTally {
    pub work: Option<ThreadWork>,
    pub completed: bool,
    pub completed_unread: bool,
    pub failed: bool,
}

/// A card's tally: completed when it neither runs nor needs the person, is not live (queued, running or waiting on
/// the person, unless fenced: a fenced thread counts as stopped), is not archived, and its last run finished (an
/// outcome, or status failed). Unread and failed are subsets of completed.
pub fn thread_tally(card: &ThreadCard) -> ThreadTally {
    let work = thread_work(card);
    let live = card.fenced.is_none()
        && matches!(
            card.status,
            ThreadStatus::Running | ThreadStatus::Queued | ThreadStatus::NeedsYou
        );
    let status_failed = card.status == ThreadStatus::Failed;
    let completed = work.is_none()
        && !live
        && card.archived_at.is_none()
        && (card.latest_run_outcome.is_some() || status_failed);
    ThreadTally {
        work,
        completed,
        completed_unread: completed && card.unread,
        failed: completed
            && (status_failed || card.latest_run_outcome == Some(LatestRunOutcome::Failed)),
    }
}

/// Lane C's instance id rule (ASCII alphanumeric first, then alphanumeric, `.`, `_`, `-`, at most 256): a row
/// with any other id would make the whole frame unserializable, so it is left out of the agent rows (it still
/// counts in the totals).
fn valid_instance_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')))
}

/// The counters, keyed by thread, with each card's `cardSeq` so an older update never overwrites a newer one. Only
/// this host's own cards count: a relayed card (`machine` set) is ignored.
#[derive(Debug, Default)]
pub struct WorkCounter {
    threads: HashMap<String, (u64, ThreadTally)>,
    /// (running, attention) per provider instance.
    agents: BTreeMap<String, (u32, u32)>,
    running: u32,
    attention: u32,
    completed: u32,
    completed_unread: u32,
    failed: u32,
    /// The store's card index epoch; counters are sent only once it is known.
    store_epoch: Option<Epoch>,
    /// One step per transition, never back (rebuilds included).
    counter_seq: u64,
}

fn bump(v: &mut u32, sign: i64) {
    *v = (i64::from(*v) + sign).clamp(0, i64::from(u32::MAX)) as u32;
}

impl WorkCounter {
    /// Counters for a store whose card index epoch is `store_epoch`.
    pub fn with_store_epoch(store_epoch: Epoch) -> Self {
        WorkCounter {
            store_epoch: Some(store_epoch),
            ..WorkCounter::default()
        }
    }

    fn add_work(&mut self, work: &ThreadWork, sign: i64) {
        let entry = self.agents.entry(work.instance_id.clone()).or_default();
        let (total, slot) = if work.attention {
            (&mut self.attention, &mut entry.1)
        } else {
            (&mut self.running, &mut entry.0)
        };
        bump(total, sign);
        bump(slot, sign);
        if *entry == (0, 0) {
            self.agents.remove(&work.instance_id);
        }
    }

    fn add(&mut self, tally: &ThreadTally, sign: i64) {
        if let Some(work) = &tally.work {
            self.add_work(work, sign);
        }
        if tally.completed {
            bump(&mut self.completed, sign);
        }
        if tally.completed_unread {
            bump(&mut self.completed_unread, sign);
        }
        if tally.failed {
            bump(&mut self.failed, sign);
        }
    }

    /// A card changed. Returns whether the counters changed (the feed wakes only then); every change is one step
    /// of `counterSeq`, whatever moved together in it.
    pub fn update(&mut self, card: &ThreadCard) -> bool {
        if card.machine.is_some() {
            return false;
        }
        let id = card.id.as_str();
        let next = thread_tally(card);
        match self.threads.get(id) {
            Some((seq, _)) if *seq > card.card_seq => return false,
            Some((_, current)) if *current == next => {
                self.threads.insert(id.to_owned(), (card.card_seq, next));
                return false;
            }
            _ => {}
        }
        // a new thread changes `total` at least
        if let Some((_, before)) = self.threads.get(id).cloned() {
            self.add(&before, -1);
        }
        self.add(&next, 1);
        self.threads.insert(id.to_owned(), (card.card_seq, next));
        self.counter_seq += 1;
        true
    }

    /// A card was removed (deleted thread). Returns whether the counters changed.
    pub fn remove(&mut self, thread_id: &str, card_seq: u64) -> bool {
        match self.threads.get(thread_id) {
            Some((seq, _)) if *seq > card_seq => false,
            Some(_) => {
                let (_, before) = self.threads.remove(thread_id).expect("present");
                self.add(&before, -1);
                self.counter_seq += 1;
                true
            }
            None => false,
        }
    }

    /// Start over from these cards (startup, after the card feed lagged or reset, and the periodic reconcile),
    /// keeping the store epoch. Returns whether any count differs from before; only then does `counterSeq` take
    /// one step, so a rebuild that finds no drift sends nothing.
    pub fn reset<'a>(&mut self, cards: impl IntoIterator<Item = &'a ThreadCard>) -> bool {
        let before = (self.work_counts(), self.agents.clone());
        let seq = self.counter_seq;
        let store_epoch = self.store_epoch.take();
        *self = WorkCounter {
            store_epoch,
            ..WorkCounter::default()
        };
        for card in cards {
            self.update(card);
        }
        let changed = (self.work_counts(), self.agents.clone()) != before;
        self.counter_seq = seq + u64::from(changed);
        changed
    }

    /// Adopt the store's card index epoch (it changes when the store opens again). A new epoch is a change.
    pub fn set_store_epoch(&mut self, epoch: Epoch) -> bool {
        if self.store_epoch.as_ref() == Some(&epoch) {
            return false;
        }
        self.store_epoch = Some(epoch);
        self.counter_seq += 1;
        true
    }

    /// (running, attention, completed, completed unread, failed, total).
    fn work_counts(&self) -> (u32, u32, u32, u32, u32, u32) {
        (
            self.running,
            self.attention,
            self.completed,
            self.completed_unread,
            self.failed,
            u32::try_from(self.threads.len()).unwrap_or(u32::MAX),
        )
    }

    /// The authoritative counters, once the store epoch is known.
    pub fn counters(&self) -> Option<ThreadCounters> {
        let (running, attention, completed, completed_unread, failed, total) = self.work_counts();
        Some(ThreadCounters {
            store_epoch: self.store_epoch.clone()?,
            counter_seq: self.counter_seq,
            running,
            attention,
            completed,
            completed_unread,
            failed,
            total,
        })
    }

    /// The counters as lane C's FleetMachineWork: agents by running descending, then instance id; at most 32; with
    /// [ThreadCounters] once the store epoch is known.
    pub fn work(&self) -> FleetMachineWork {
        let mut agents: Vec<FleetAgentWork> = self
            .agents
            .iter()
            .filter(|(id, _)| valid_instance_id(id))
            .map(|(id, (running, attention))| FleetAgentWork {
                instance_id: id.as_str().into(),
                running: *running,
                attention: *attention,
            })
            .collect();
        // BTreeMap order is instance id ascending; a stable sort by running keeps it within a tie.
        agents.sort_by_key(|a| std::cmp::Reverse(a.running));
        agents.truncate(MAX_AGENTS);
        FleetMachineWork {
            running: self.running,
            attention: self.attention,
            agents,
            counters: self.counters(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lane C's ThreadCard fixture (a running card), changed per case.
    fn card(
        id: &str,
        seq: u64,
        status: &str,
        asks: u32,
        resends: Option<u32>,
        instance: &str,
    ) -> ThreadCard {
        let mut v: serde_json::Value = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/thread_card/active_run.json"
        ))
        .unwrap();
        v["id"] = id.into();
        v["cardSeq"] = seq.into();
        v["status"] = status.into();
        v["engine"]["providerInstanceId"] = instance.into();
        v["engine"]["modelSelection"]["instanceId"] = instance.into();
        if asks > 0 {
            v["openAsks"] = asks.into();
        }
        if let Some(r) = resends {
            v["openResends"] = r.into();
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_thread_counts_once_and_attention_wins_over_running() {
        let mut c = WorkCounter::default();
        assert!(c.update(&card("a", 1, "running", 0, None, "codex")));
        assert!(c.update(&card("b", 1, "running", 1, None, "codex")));
        assert!(c.update(&card("c", 1, "idle", 0, Some(1), "claude")));
        // idle without asks adds nothing to running or attention (it still counts in P1's total)
        c.update(&card("d", 1, "idle", 0, None, "codex"));
        let w = c.work();
        assert_eq!((w.running, w.attention), (1, 2));
        let rows: Vec<_> = w
            .agents
            .iter()
            .map(|a| (a.instance_id.as_str().to_owned(), a.running, a.attention))
            .collect();
        // Running descending, then instance id.
        assert_eq!(rows, vec![("codex".into(), 1, 1), ("claude".into(), 0, 1)]);
        // Equals what serde writes and reads back as lane C's type.
        let json = serde_json::to_string(&w).unwrap();
        assert_eq!(serde_json::from_str::<FleetMachineWork>(&json).unwrap(), w);
    }

    /// The host republishes a fenced card at the same cardSeq: it stops counting, running or not.
    #[test]
    fn a_fenced_thread_counts_as_stopped() {
        let mut c = WorkCounter::default();
        c.update(&card("a", 3, "running", 0, None, "codex"));
        c.update(&card("b", 3, "running", 1, None, "codex"));
        assert_eq!((c.work().running, c.work().attention), (1, 1));
        for id in ["a", "b"] {
            let mut fenced = card(id, 3, "running", u32::from(id == "b"), None, "codex");
            fenced.fenced = Some(goat2_contracts::ThreadFence {
                at: goat2_contracts::IsoDateTime("2026-11-30T00:00:00.000Z".into()),
                reason: goat2_contracts::FenceReason::LogWriteFailed,
            });
            assert!(c.update(&fenced), "same cardSeq, fenced: {id}");
        }
        assert_eq!((c.work().running, c.work().attention), (0, 0));
        assert!(c.work().agents.is_empty());
    }

    #[test]
    fn changes_move_counts_and_older_updates_are_ignored() {
        let mut c = WorkCounter::default();
        c.update(&card("a", 2, "running", 0, None, "codex"));
        // An older card (seq 1) never overwrites the newer one.
        assert!(!c.update(&card("a", 1, "idle", 0, None, "codex")));
        assert_eq!(c.work().running, 1);
        // The same state at a newer seq is not a change.
        assert!(!c.update(&card("a", 3, "running", 0, None, "codex")));
        // Running -> needs you -> idle.
        assert!(c.update(&card("a", 4, "running", 2, None, "codex")));
        assert_eq!((c.work().running, c.work().attention), (0, 1));
        assert!(c.update(&card("a", 5, "idle", 0, None, "codex")));
        assert_eq!((c.work().running, c.work().attention), (0, 0));
        assert!(c.work().agents.is_empty());
        // Removal at an older seq is ignored; at a newer one it drops the thread.
        c.update(&card("b", 7, "running", 0, None, "codex"));
        assert!(!c.remove("b", 6));
        assert!(c.remove("b", 8));
        assert_eq!(c.work().running, 0);
    }

    #[test]
    fn reset_starts_over_and_agent_rows_stay_within_lane_c_bounds() {
        let mut c = WorkCounter::default();
        c.update(&card("gone", 1, "running", 0, None, "codex"));
        let cards: Vec<ThreadCard> = (0..40)
            .map(|i| {
                card(
                    &format!("t{i}"),
                    1,
                    "running",
                    0,
                    None,
                    &format!("inst{i:02}"),
                )
            })
            .collect();
        c.reset(cards.iter());
        let w = c.work();
        assert_eq!(w.running, 40, "the thread missing from the store is gone");
        assert_eq!(w.agents.len(), MAX_AGENTS);
        assert_eq!(w.agents[0].instance_id.as_str(), "inst00");
        assert!(serde_json::to_string(&w).is_ok());
    }

    fn finished(id: &str, seq: u64, outcome: &str, unread: bool) -> ThreadCard {
        let mut c = card(id, seq, "idle", 0, None, "codex");
        c.latest_run_outcome = Some(serde_json::from_value(serde_json::json!(outcome)).unwrap());
        c.unread = unread;
        c
    }

    fn counts(c: &WorkCounter) -> (u64, [u32; 6]) {
        let t = c.counters().expect("store epoch known");
        (
            t.counter_seq,
            [
                t.running,
                t.attention,
                t.completed,
                t.completed_unread,
                t.failed,
                t.total,
            ],
        )
    }

    /// P1: running -> completed moves {running: -1, completed: +1} in ONE counterSeq step; reading it moves only the
    /// unread count; a failed run is completed and failed; removal drops the total.
    #[test]
    fn a_finished_run_moves_running_to_completed_in_one_step() {
        let mut c = WorkCounter::with_store_epoch(Epoch::new("e1"));
        assert_eq!(counts(&c), (0, [0, 0, 0, 0, 0, 0]));
        assert!(c.update(&card("a", 1, "running", 0, None, "codex")));
        assert_eq!(counts(&c), (1, [1, 0, 0, 0, 0, 1]));
        assert!(c.update(&finished("a", 2, "completed", true)));
        assert_eq!(counts(&c), (2, [0, 0, 1, 1, 0, 1]), "one step");
        // mark_read republishes the same cardSeq with unread false
        assert!(c.update(&finished("a", 2, "completed", false)));
        assert_eq!(counts(&c), (3, [0, 0, 1, 0, 0, 1]));
        assert!(
            !c.update(&finished("a", 3, "completed", false)),
            "no change, no step"
        );
        assert_eq!(counts(&c).0, 3);
        assert!(c.update(&finished("b", 1, "failed", true)));
        assert_eq!(counts(&c), (4, [0, 0, 2, 1, 1, 2]));
        // an older card never wins
        assert!(!c.update(&card("b", 0, "running", 0, None, "codex")));
        assert!(c.remove("b", 2));
        assert_eq!(counts(&c), (5, [0, 0, 1, 0, 0, 1]));
        assert_eq!(c.work().counters, c.counters());
    }

    #[test]
    fn live_archived_never_run_and_relayed_cards_are_not_completed() {
        let mut c = WorkCounter::with_store_epoch(Epoch::new("e1"));
        // a new thread that never ran counts in total only
        c.update(&card("new", 1, "idle", 0, None, "codex"));
        // asks win over a finished outcome: attention, not completed
        let mut asking = finished("ask", 1, "completed", true);
        asking.open_asks = 1;
        c.update(&asking);
        let mut queued = finished("queued", 1, "completed", false);
        queued.status = ThreadStatus::Queued;
        c.update(&queued);
        let mut archived = finished("archived", 1, "failed", true);
        archived.archived_at = Some("2026-12-01T00:00:00Z".into());
        c.update(&archived);
        // status failed without an outcome is a failed completion
        c.update(&card("broke", 1, "failed", 0, None, "codex"));
        let mut relayed = finished("remote", 1, "completed", true);
        relayed.machine =
            Some(serde_json::from_value(serde_json::json!({"nodeId":"m","name":"m"})).unwrap());
        assert!(
            !c.update(&relayed),
            "a relayed card is never this host's thread"
        );
        assert_eq!(counts(&c).1, [0, 1, 1, 0, 1, 5]);
        // a fenced running card counts as stopped: completed when its last run finished
        let mut fenced = finished("fenced", 1, "interrupted", false);
        fenced.status = ThreadStatus::Running;
        fenced.fenced = Some(goat2_contracts::ThreadFence {
            at: goat2_contracts::IsoDateTime("2026-11-30T00:00:00.000Z".into()),
            reason: goat2_contracts::FenceReason::LogWriteFailed,
        });
        c.update(&fenced);
        assert_eq!(counts(&c).1, [0, 1, 2, 0, 1, 6]);
    }

    /// Rebuild repairs drift with one step and sends nothing when there is none; the seq never goes back.
    #[test]
    fn reset_steps_only_on_drift_and_counters_wait_for_the_store_epoch() {
        let mut none = WorkCounter::default();
        none.update(&finished("a", 1, "completed", false));
        assert_eq!(
            none.counters(),
            None,
            "no epoch yet: no counters on the wire"
        );
        assert!(none.set_store_epoch(Epoch::new("e1")));
        assert!(!none.set_store_epoch(Epoch::new("e1")));

        let mut c = WorkCounter::with_store_epoch(Epoch::new("e1"));
        let cards = [
            finished("a", 1, "completed", true),
            card("b", 1, "running", 0, None, "codex"),
        ];
        assert!(c.reset(cards.iter()));
        assert_eq!(counts(&c), (1, [1, 0, 1, 1, 0, 2]));
        assert!(!c.reset(cards.iter()), "the same cards: no drift");
        assert_eq!(counts(&c).0, 1);
        // a missed removal is repaired by the rebuild in one step
        assert!(c.reset(cards[..1].iter()));
        assert_eq!(counts(&c), (2, [0, 0, 1, 1, 0, 1]));
        assert_eq!(c.counters().unwrap().store_epoch, Epoch::new("e1"));
    }
}
