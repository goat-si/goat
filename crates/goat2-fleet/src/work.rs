//! This machine's work counters for the fleet feed (lane C's FleetMachineWork, R-C3): threads running and threads
//! that need the person, in total and per provider instance. Kept by the host from card changes, one thread at a
//! time, so the fleet feed never walks every thread (PRD perf.md #14). Each thread counts once and attention wins over
//! running (v1 fleetThreadStates, packages/client-runtime/src/state/fleet.ts:116 @916b5ccc1b2); attention is the inbox
//! rule (openAsks + openResends > 0), running a live run.

use std::collections::{BTreeMap, HashMap};

use goat2_contracts::{FleetAgentWork, FleetMachineWork, ThreadCard, ThreadStatus};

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

/// The counters, keyed by thread, with each card's `cardSeq` so an older update never overwrites a newer one.
#[derive(Debug, Default)]
pub struct WorkCounter {
    threads: HashMap<String, (u64, Option<ThreadWork>)>,
    /// (running, attention) per provider instance.
    agents: BTreeMap<String, (u32, u32)>,
    running: u32,
    attention: u32,
}

impl WorkCounter {
    fn add(&mut self, work: &ThreadWork, sign: i64) {
        let entry = self.agents.entry(work.instance_id.clone()).or_default();
        let (total, slot) = if work.attention {
            (&mut self.attention, &mut entry.1)
        } else {
            (&mut self.running, &mut entry.0)
        };
        let bump = |v: &mut u32| *v = (i64::from(*v) + sign).clamp(0, i64::from(u32::MAX)) as u32;
        bump(total);
        bump(slot);
        if *entry == (0, 0) {
            self.agents.remove(&work.instance_id);
        }
    }

    /// A card changed. Returns whether the counters changed (the feed wakes only then).
    pub fn update(&mut self, card: &ThreadCard) -> bool {
        let id = card.id.as_str();
        let next = thread_work(card);
        match self.threads.get(id) {
            Some((seq, _)) if *seq > card.card_seq => return false,
            Some((_, current)) if *current == next => {
                self.threads.insert(id.to_owned(), (card.card_seq, next));
                return false;
            }
            // A new thread that neither runs nor needs the person changes no count.
            None if next.is_none() => {
                self.threads.insert(id.to_owned(), (card.card_seq, None));
                return false;
            }
            _ => {}
        }
        if let Some((_, Some(before))) = self.threads.get(id).cloned() {
            self.add(&before, -1);
        }
        if let Some(work) = &next {
            self.add(work, 1);
        }
        self.threads.insert(id.to_owned(), (card.card_seq, next));
        true
    }

    /// A card was removed (deleted thread). Returns whether the counters changed.
    pub fn remove(&mut self, thread_id: &str, card_seq: u64) -> bool {
        match self.threads.get(thread_id) {
            Some((seq, _)) if *seq > card_seq => false,
            Some(_) => {
                let (_, before) = self.threads.remove(thread_id).expect("present");
                match before {
                    Some(work) => {
                        self.add(&work, -1);
                        true
                    }
                    None => false,
                }
            }
            None => false,
        }
    }

    /// Start over from these cards (startup, or after the card feed lagged).
    pub fn reset<'a>(&mut self, cards: impl IntoIterator<Item = &'a ThreadCard>) {
        *self = WorkCounter::default();
        for card in cards {
            self.update(card);
        }
    }

    /// The counters as lane C's FleetMachineWork: agents by running descending, then instance id; at most 32.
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
        assert!(
            !c.update(&card("d", 1, "idle", 0, None, "codex")),
            "idle without asks adds nothing"
        );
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
}
