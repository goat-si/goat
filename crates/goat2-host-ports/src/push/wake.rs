//! Who woke each run, so only work a person asked for rings when it ends (owner anti-spam rule 2026-12-12), and the
//! first line of the answer it ended with ([super::preview]). Fed from the live log lines [super::ring] sees: an
//! input's source when it is accepted, the inputs a run starts with, and a steer delivered into a running run.

use super::preview::alert_preview;
use goat2_contracts::{
    InputAccepted, InputDelivered, InputId, InputSource, ItemCompleted, RunId, RunStarted,
    TurnItemBody,
};
use std::collections::{HashMap, VecDeque};

/// Runs and pending inputs remembered at most; the oldest are forgotten first.
const MAX_TRACKED: usize = 1024;

/// What woke a run, weakest first: a run holds the strongest wake among its inputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Wake {
    /// No person and no child report: a schedule, a pull request or remote report, a system or agent message, a
    /// goal continuation, or a run this host did not see start.
    #[default]
    Automated,
    /// A child's report coming back (InputSource::Child).
    Child,
    /// A person's own message (InputSource::is_human).
    Human,
}

impl Wake {
    fn of(source: &InputSource) -> Self {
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

#[derive(Default)]
pub struct RunWakes {
    inputs: HashMap<InputId, Wake>,
    runs: HashMap<RunId, RunNote>,
    order: VecDeque<RunId>,
}

impl RunWakes {
    pub fn input_accepted(&mut self, accepted: &InputAccepted) {
        let wake = Wake::of(&accepted.from);
        if wake == Wake::Automated {
            return;
        }
        if self.inputs.len() >= MAX_TRACKED {
            self.inputs.clear();
        }
        self.inputs.insert(accepted.input_id.clone(), wake);
    }

    pub fn run_started(&mut self, started: &RunStarted) {
        let wake = started
            .input_ids
            .iter()
            .filter_map(|id| self.inputs.remove(id))
            .max()
            .unwrap_or_default();
        while self.order.len() >= MAX_TRACKED {
            if let Some(old) = self.order.pop_front() {
                self.runs.remove(&old);
            }
        }
        self.order.push_back(started.run_id.clone());
        self.runs
            .insert(started.run_id.clone(), RunNote { wake, reply: None });
    }

    /// A steer joins the run it is delivered into: a person's steer makes it the person's run.
    pub fn input_delivered(&mut self, delivered: &InputDelivered) {
        let Some(wake) = self.inputs.remove(&delivered.input_id) else {
            return;
        };
        if let Some(run) = self.runs.get_mut(&delivered.run_id) {
            run.wake = run.wake.max(wake);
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
        if let Some(run) = self.runs.get_mut(&done.run_id)
            && let Some(preview) = alert_preview(text)
        {
            run.reply = Some(preview);
        }
    }

    /// The run's wake; a run this host did not see start counts as automated.
    pub fn wake(&self, run: &RunId) -> Wake {
        self.runs.get(run).map(|r| r.wake).unwrap_or_default()
    }

    /// The first line of the run's last answer, if it gave one.
    pub fn reply(&self, run: &RunId) -> Option<String> {
        self.runs.get(run).and_then(|r| r.reply.clone())
    }
}
