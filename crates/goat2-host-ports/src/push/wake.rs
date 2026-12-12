//! Who woke each run, so only work a person asked for rings when it ends (owner anti-spam rule 2026-12-12), and the
//! first line of the answer it ended with ([super::preview]). Fed from the live log lines [super::ring] sees: an
//! input's source when it is accepted, the inputs a run starts with, and a steer the engine took into a running run.
//! Inputs accepted before this host started (a queue that outlived a restart) are recalled from the thread's log.

use super::preview::alert_preview;
use goat2_contracts::{
    DeliveryOutcome, InputAccepted, InputDelivered, InputId, InputSource, ItemCompleted, LogEvent,
    RunId, ThreadId, TurnItemBody,
};
use goat2_host_store::ThreadStore;
use std::collections::{HashMap, HashSet, VecDeque};

/// Runs and pending inputs remembered at most; the oldest are forgotten first.
const MAX_TRACKED: usize = 1024;
/// Log lines read back per page, and pages at most, when recalling inputs accepted before a restart.
const RECALL_PAGE: usize = 256;
const RECALL_PAGES: usize = 8;

/// What woke a run, weakest first: a run holds the strongest wake among its inputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Wake {
    /// No person and no child report: a schedule, a pull request or remote report, a system or agent message, a
    /// goal continuation, or inputs this host cannot place.
    #[default]
    Automated,
    /// A child's report coming back (InputSource::Child).
    Child,
    /// A person's own message (InputSource::is_human).
    Human,
}

impl Wake {
    pub fn of(source: &InputSource) -> Self {
        if source.is_human() {
            Wake::Human
        } else if matches!(source, InputSource::Child { .. }) {
            Wake::Child
        } else {
            Wake::Automated
        }
    }
}

#[derive(Default)]
struct RunNote {
    wake: Wake,
    reply: Option<String>,
}

/// A bounded map that forgets its oldest entry when full.
struct Recent<K, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
}

impl<K, V> Default for Recent<K, V> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}

impl<K: Clone + Eq + std::hash::Hash, V> Recent<K, V> {
    fn insert(&mut self, key: K, value: V) {
        if self.map.insert(key.clone(), value).is_none() {
            self.order.push_back(key);
        }
        while self.map.len() > MAX_TRACKED {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            self.map.remove(&old);
        }
        // Keys removed elsewhere leave stale order entries; drop them once they outnumber the live ones.
        if self.order.len() > 2 * MAX_TRACKED {
            let map = &self.map;
            self.order.retain(|key| map.contains_key(key));
        }
    }
}

#[derive(Default)]
pub struct RunWakes {
    inputs: Recent<InputId, Wake>,
    runs: Recent<RunId, RunNote>,
}

impl RunWakes {
    pub fn input_accepted(&mut self, accepted: &InputAccepted) {
        self.inputs
            .insert(accepted.input_id.clone(), Wake::of(&accepted.from));
    }

    /// The strongest wake among a starting run's inputs this host saw accepted, and the inputs it did not see.
    pub fn take_inputs(&mut self, inputs: &[InputId]) -> (Wake, Vec<InputId>) {
        let mut wake = Wake::Automated;
        let mut unseen = Vec::new();
        for id in inputs {
            match self.inputs.map.remove(id) {
                Some(w) => wake = wake.max(w),
                None => unseen.push(id.clone()),
            }
        }
        (wake, unseen)
    }

    pub fn run_started(&mut self, run: &RunId, wake: Wake) {
        self.runs.insert(run.clone(), RunNote { wake, reply: None });
    }

    /// A steer the engine took joins the run it went into: a person's steer makes it the person's run. A declined
    /// or unanswered steer stays queued for a later run; a refused one never runs.
    pub fn input_delivered(&mut self, delivered: &InputDelivered) {
        match delivered.outcome {
            DeliveryOutcome::Accepted => {
                let Some(wake) = self.inputs.map.remove(&delivered.input_id) else {
                    return;
                };
                if let Some(run) = self.runs.map.get_mut(&delivered.run_id) {
                    run.wake = run.wake.max(wake);
                }
            }
            DeliveryOutcome::Refused => {
                self.inputs.map.remove(&delivered.input_id);
            }
            _ => {}
        }
    }

    /// Keeps the first line of the run's newest top-level answer (only the start of it is read).
    pub fn item_completed(&mut self, done: &ItemCompleted) {
        if done.item.parent_item_id.is_some() {
            return;
        }
        let TurnItemBody::AssistantMessage { text, .. } = &done.item.body else {
            return;
        };
        if let Some(run) = self.runs.map.get_mut(&done.run_id)
            && let Some(preview) = alert_preview(text)
        {
            run.reply = Some(preview);
        }
    }

    /// The run's wake; a run this host did not see start counts as automated.
    pub fn wake(&self, run: &RunId) -> Wake {
        self.runs.map.get(run).map(|r| r.wake).unwrap_or_default()
    }

    /// The first line of the run's last answer, if it gave one.
    pub fn reply(&self, run: &RunId) -> Option<String> {
        self.runs.map.get(run).and_then(|r| r.reply.clone())
    }
}

/// The strongest wake among inputs this host did not see accepted (it started after they were queued): their
/// input.accepted lines, read back from the end of the thread's log, at most RECALL_PAGES pages. Runs only for such
/// inputs, so a host that saw them live never reads the log here. Inputs not found count as automated.
pub fn recall_wake(store: &dyn ThreadStore, thread: &ThreadId, inputs: &[InputId]) -> Wake {
    let mut wanted: HashSet<&InputId> = inputs.iter().collect();
    let mut wake = Wake::Automated;
    let Some(head) = store.last_seq(thread) else {
        return wake;
    };
    let mut before = head.saturating_add(1);
    for _ in 0..RECALL_PAGES {
        let Ok((lines, more, first)) = store.read_page_cursor(thread, before, RECALL_PAGE) else {
            return wake;
        };
        for line in lines.iter().rev() {
            if let LogEvent::InputAccepted(accepted) = &line.event
                && wanted.remove(&accepted.input_id)
            {
                wake = wake.max(Wake::of(&accepted.from));
            }
        }
        if wanted.is_empty() {
            return wake;
        }
        match first {
            Some(first) if more && first < before => before = first,
            _ => return wake,
        }
    }
    wake
}
