// Parity-Pair: packages/bot-face/src/engine/motion.ts
//! What a face will do at a later step.

use crate::rig::Cue;

/// One thing planned for a step.
pub(crate) struct Planned {
    pub(crate) at: i64,
    /// The person asked for it, so a change of state does not drop it.
    pub(crate) asked: bool,
    pub(crate) what: Plan,
}

pub(crate) enum Plan {
    Cue {
        cue: Cue,
        yaw: f64,
        pitch: f64,
        side: f64,
    },
    Blink,
    Kick {
        left: f64,
        right: f64,
    },
}

/// Sorted by step.
#[derive(Default)]
pub(crate) struct Plans(Vec<Planned>);

impl Plans {
    /// Plans go behind the ones for the same step.
    pub(crate) fn add(&mut self, planned: Planned) {
        let i = self.0.partition_point(|other| other.at <= planned.at);
        self.0.insert(i, planned);
    }

    pub(crate) fn take_due(&mut self, tick: i64) -> Option<Planned> {
        self.next_at()
            .is_some_and(|at| at <= tick)
            .then(|| self.0.remove(0))
    }

    pub(crate) fn next_at(&self) -> Option<i64> {
        self.0.first().map(|planned| planned.at)
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    /// Drops every plan but these, and moves these back by `delay` steps.
    pub(crate) fn keep(&mut self, keep: impl Fn(&Planned) -> bool, delay: i64) {
        self.0.retain(keep);
        for planned in &mut self.0 {
            planned.at += delay;
        }
    }

    /// Whether a planned cue brings the gaze home.
    pub(crate) fn go_home(&self) -> bool {
        let home = |planned: &Planned| matches!(&planned.what, Plan::Cue { cue, .. } if cue.home);
        self.0.iter().any(home)
    }
}
