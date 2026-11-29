//! Host-side batching: card changes that arrive inside one window go out as one push.
//!
//! A window opens with the first change after a quiet moment and closes `window` later; a card
//! changed twice inside it is sent once, with its latest value. Machines report on their own
//! schedule ([ChurnSchedule]), so a window holds whatever reached the host in it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Allowed batch windows (PRD perf.md #14 invariant 6: 16-50 ms).
pub const BATCH_MS_RANGE: std::ops::RangeInclusive<u64> = 16..=50;

#[derive(Debug)]
pub struct Batcher {
    window: Duration,
    opened: Option<Instant>,
    pending: BTreeSet<usize>,
}

impl Batcher {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            opened: None,
            pending: BTreeSet::new(),
        }
    }

    /// Changed card indexes reaching the host at `now`.
    pub fn add(&mut self, now: Instant, changed: impl IntoIterator<Item = usize>) {
        let before = self.pending.len();
        self.pending.extend(changed);
        if self.opened.is_none() && self.pending.len() > before {
            self.opened = Some(now);
        }
    }

    /// When the open window closes, if one is open.
    pub fn deadline(&self) -> Option<Instant> {
        self.opened.map(|at| at + self.window)
    }

    /// When the open window opened, if one is open.
    pub fn opened(&self) -> Option<Instant> {
        self.opened
    }

    /// The window's cards once it has closed (ascending index order), else nothing.
    pub fn take_due(&mut self, now: Instant) -> Option<Vec<usize>> {
        let deadline = self.deadline()?;
        if now < deadline {
            return None;
        }
        self.opened = None;
        Some(std::mem::take(&mut self.pending).into_iter().collect())
    }

    /// Forget pending changes (an epoch change renumbered every card).
    pub fn clear(&mut self) {
        self.opened = None;
        self.pending.clear();
    }
}

/// When each machine reports: machine `m` first at `start + m * period / machines`, then every
/// `period`. The machines are spread evenly over the period, so changes reach the host as a
/// steady stream rather than one spike per period.
#[derive(Debug)]
pub struct ChurnSchedule {
    period: Duration,
    next: Vec<Instant>,
}

impl ChurnSchedule {
    pub fn new(start: Instant, period: Duration, machines: usize) -> Self {
        let step = period / machines.max(1) as u32;
        Self {
            period,
            next: (0..machines).map(|m| start + step * m as u32).collect(),
        }
    }

    /// The next time any machine reports.
    pub fn next_due(&self) -> Option<Instant> {
        self.next.iter().min().copied()
    }

    /// Machines due at `now`, each rescheduled one period later (missed periods are skipped, not
    /// replayed in a burst).
    pub fn take_due(&mut self, now: Instant) -> Vec<usize> {
        let mut due = Vec::new();
        for (m, next) in self.next.iter_mut().enumerate() {
            if *next <= now {
                due.push(m);
                while *next <= now {
                    *next += self.period;
                }
            }
        }
        due
    }

    /// Restart the schedule from `start` (churn switched back on).
    pub fn restart(&mut self, start: Instant) {
        let machines = self.next.len();
        *self = Self::new(start, self.period, machines);
    }
}
