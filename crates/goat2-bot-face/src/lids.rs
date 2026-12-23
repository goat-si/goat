// Parity-Pair: packages/bot-face/src/engine/motion.ts
//! The eyelids: a blink, and the longer blink that hides the eyes while a state change swaps them.

use crate::math::nearest;
use crate::rig::{Blink, Rig};

pub(crate) struct Lids {
    blink: &'static Blink,
    steps_per_second: f64,
    /// When the running blink and the running state change began.
    blink_start: Option<i64>,
    swap_start: Option<i64>,
}

impl Lids {
    pub(crate) fn new(rig: &'static Rig) -> Self {
        Self {
            blink: &rig.blink,
            steps_per_second: rig.steps_per_second,
            blink_start: None,
            swap_start: None,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.blink_start = None;
        self.swap_start = None;
    }

    pub(crate) fn busy(&self) -> bool {
        self.blink_start.is_some() || self.swap_start.is_some()
    }

    /// A blink that already runs goes on.
    pub(crate) fn blink(&mut self, tick: i64) {
        self.blink_start.get_or_insert(tick);
    }

    /// Goes on closing from lids that are this far open.
    pub(crate) fn blink_from(&mut self, open: f64, tick: i64) {
        self.blink_start = Some(tick - self.closing_steps(open));
    }

    /// The same for a state change.
    pub(crate) fn swap_from(&mut self, open: f64, tick: i64) {
        self.swap_start = Some(tick - self.closing_steps(open));
    }

    /// How many steps into a blink the closing lids are this far open.
    fn closing_steps(&self, open: f64) -> i64 {
        let lid = &self.blink.lid;
        let shut = self.steps(lid.keys().nth(1).map_or(0.0, |key| key[0]));
        let still_wider = |step: &i64| lid.at(*step as f64 / self.steps_per_second) > open;
        (0..shut).take_while(still_wider).count() as i64
    }

    /// Ends what is over, and says whether the eyes of the new state show now.
    pub(crate) fn end_timers(&mut self, tick: i64) -> bool {
        let length = self.steps(self.blink.lid.end());
        let over = |start: &mut i64| tick - *start >= length;
        let swapped = self
            .swap_start
            .is_some_and(|start| tick - start >= self.steps(self.blink.swap_at));
        self.blink_start.take_if(over);
        self.swap_start.take_if(over);
        swapped
    }

    /// How far the lids are open, the more closed of the two. Nothing when neither runs.
    pub(crate) fn open(&self, tick: i64) -> Option<f64> {
        let at = |start: i64| {
            let time = (tick - start) as f64 / self.steps_per_second;
            self.blink.lid.at(time)
        };
        let both = [self.blink_start, self.swap_start];
        both.into_iter().flatten().map(at).reduce(f64::min)
    }

    fn steps(&self, seconds: f64) -> i64 {
        nearest(seconds * self.steps_per_second) as i64
    }
}
