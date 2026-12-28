//! Who woke each run, so only work a person asked for rings when it ends (owner anti-spam rule 2026-12-12), and the
//! summary of the answer it ended with ([super::content]). An input's source comes from its live input.accepted
//! line and again from the durable queue just before its run.started or input.steering is written
//! ([super::doorbell::Doorbell::note_inputs]), so a queue that outlived a restart keeps its sources; then the inputs a
//! run starts with and a steer the engine took into a running run decide the run's wake.

use super::content::summary;
use goat2_contracts::{
    AssistantMessagePhase, DeliveryOutcome, InputAccepted, InputDelivered, InputId, InputSource,
    ItemCompleted, RunId, RunStarted, TurnItemBody,
};
use std::collections::{HashMap, VecDeque};

/// Runs and pending inputs remembered at most; the oldest are forgotten first.
const MAX_TRACKED: usize = 1024;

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
    /// Its end already rang.
    rang: bool,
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
        // A wake that asks a bot to report its workers' results rings as their reports do.
        let wake =
            if (accepted.client_request_id).starts_with(crate::bot::held_results::HELD_WAKE_KEY) {
                Wake::Child
            } else {
                Wake::of(&accepted.from)
            };
        self.inputs.insert(accepted.input_id.clone(), wake);
    }

    /// Who wrote an input, from its input.accepted line or the durable queue.
    pub fn note_input(&mut self, input: &InputId, source: &InputSource) {
        // The queue does not know the kind of a wake: what the live line said stays.
        let known = self.inputs.map.get(input).copied().unwrap_or_default();
        self.inputs
            .insert(input.clone(), known.max(Wake::of(source)));
    }

    /// A run holds the strongest wake among its inputs; one with none (a continuation) is automated.
    pub fn run_started(&mut self, started: &RunStarted) {
        let wake = started
            .input_ids
            .iter()
            .filter_map(|id| self.inputs.map.remove(id))
            .max()
            .unwrap_or_default();
        self.runs.insert(
            started.run_id.clone(),
            RunNote {
                wake,
                ..RunNote::default()
            },
        );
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

    /// Keeps the summary of the run's newest top-level answer. What an engine says while it works, or a part of an
    /// answer, is not one.
    pub fn item_completed(&mut self, done: &ItemCompleted) {
        if done.item.parent_item_id.is_some() {
            return;
        }
        let TurnItemBody::AssistantMessage { text, phase, .. } = &done.item.body else {
            return;
        };
        if matches!(
            phase,
            Some(AssistantMessagePhase::Commentary | AssistantMessagePhase::PartialAnswer)
        ) {
            return;
        }
        if let Some(run) = self.runs.map.get_mut(&done.run_id)
            && let Some(reply) = summary(text)
        {
            run.reply = Some(reply);
        }
    }

    /// Whether nothing rang for the end of a run yet; from now on something did. Several routines can share a run, and
    /// a person can join it.
    pub fn rings_first(&mut self, run: &RunId) -> bool {
        if !self.runs.map.contains_key(run) {
            self.runs.insert(run.clone(), RunNote::default());
        }
        self.runs
            .map
            .get_mut(run)
            .is_none_or(|note| !std::mem::replace(&mut note.rang, true))
    }

    /// The run's wake; a run this host did not see start counts as automated.
    pub fn wake(&self, run: &RunId) -> Wake {
        self.runs.map.get(run).map(|r| r.wake).unwrap_or_default()
    }

    /// The summary of the run's last answer, if it gave one.
    pub fn reply(&self, run: &RunId) -> Option<String> {
        self.runs.map.get(run).and_then(|r| r.reply.clone())
    }
}
