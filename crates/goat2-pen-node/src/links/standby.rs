//! Standby uplinks: opened only while every primary uplink is down, closed once a primary holds again.
//!
//! All primaries down without a break for [`STANDBY_OPEN_AFTER`] plus a random part of [`STANDBY_OPEN_JITTER`] (nodes
//! that lost the same relay do not all arrive on the standby at once) opens them; a primary up without a break for
//! [`STANDBY_CLOSE_AFTER`] closes them with 1000. [`StandbyGate`] hears every uplink change as it happens, so a primary
//! that was up between two looks still restarts the wait. Time asleep does not count: the links' clock stands still.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::Links;
use super::slots::{State, admits, lock};
use crate::runtime::Core;
use crate::runtime::bus::StopSignal;
use crate::runtime::relays::SOURCE_FALLBACK;

/// How long every primary uplink is down before the standby uplinks open.
pub const STANDBY_OPEN_AFTER: Duration = Duration::from_secs(30);
/// The largest random addition to [`STANDBY_OPEN_AFTER`].
pub const STANDBY_OPEN_JITTER: Duration = Duration::from_secs(10);
/// How long a primary uplink holds before the standby uplinks close.
pub const STANDBY_CLOSE_AFTER: Duration = Duration::from_secs(60);

/// What the gate asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    Open,
    Close,
}

/// Where the standby uplinks stand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum StandbyGate {
    /// No uplink runs, or none stands by.
    #[default]
    Idle,
    /// Closed, a primary is up.
    Closed,
    /// Closed, every primary is down: they open at this time.
    Opening(Instant),
    /// Open, every primary is down.
    Open,
    /// Open, a primary is up again: they close at this time.
    Closing(Instant),
}

impl StandbyGate {
    /// Hears whether a primary uplink is up at `now`; `delay` draws the wait of a new outage.
    pub(super) fn observe(&mut self, now: Instant, up: bool, delay: impl FnOnce() -> Duration) {
        *self = match (*self, up) {
            (Self::Closed, false) => Self::Opening(now + delay()),
            (Self::Opening(_), true) => Self::Closed,
            (Self::Open, true) => Self::Closing(now + STANDBY_CLOSE_AFTER),
            (Self::Closing(_), false) => Self::Open,
            (same, _) => same,
        };
    }

    /// The next time [`Self::turn`] has something to do.
    pub(super) fn due(&self) -> Option<Instant> {
        match self {
            Self::Opening(at) | Self::Closing(at) => Some(*at),
            _ => None,
        }
    }

    /// The change due at `now`, taken.
    pub(super) fn turn(&mut self, now: Instant) -> Option<Turn> {
        if self.due().is_none_or(|at| now < at) {
            return None;
        }
        let (next, turn) = match self {
            Self::Opening(_) => (Self::Open, Turn::Open),
            _ => (Self::Closed, Turn::Close),
        };
        *self = next;
        Some(turn)
    }

    /// Whether the standby uplinks are open.
    pub(super) fn is_open(&self) -> bool {
        matches!(self, Self::Open | Self::Closing(_))
    }
}

impl Links {
    fn open_delay(&self) -> Duration {
        let ms = u64::try_from(STANDBY_OPEN_JITTER.as_millis()).unwrap_or(u64::MAX);
        STANDBY_OPEN_AFTER + Duration::from_millis((self.opts.net.jitter)(ms))
    }

    /// The standby relays the node holds back, with their source: configured, learned, and (while relay recovery may use
    /// them) this build's.
    fn held_back(&self, core: &Core, st: &State) -> Vec<(String, &'static str)> {
        let p = self.plan_locked(core, st);
        let own = p.configured.into_iter().map(|u| (u, ""));
        let learned = p
            .learned
            .into_iter()
            .map(|u| (u, crate::runtime::relays::SOURCE_LEARNED));
        let fallback = p.fallback.into_iter().map(|u| (u, SOURCE_FALLBACK));
        own.chain(learned)
            .chain(fallback)
            .filter(|(u, _)| core.stands_by(u))
            .collect()
    }

    /// New uplinks run (or none): every primary counts as down from here on.
    pub(super) fn restart_standby_gate(&self, core: &Core, st: &State) {
        let mut gate = lock(&self.standby);
        *gate = if st.run.is_some() && !self.held_back(core, st).is_empty() {
            StandbyGate::Opening(self.opts.clock.now() + self.open_delay())
        } else {
            StandbyGate::Idle
        };
        drop(gate);
        self.standby_changed.notify_one();
    }

    /// An uplink of the current list changed (the caller holds the slot state lock).
    pub(super) fn observe_primaries(&self, st: &State) {
        let up = st.slots.iter().any(|s| !s.standby && s.state() == "up");
        let mut gate = lock(&self.standby);
        let before = *gate;
        gate.observe(self.opts.clock.now(), up, || self.open_delay());
        if *gate != before {
            self.standby_changed.notify_one();
        }
    }

    /// Whether the standby uplinks are open now.
    pub fn standby_open(&self) -> bool {
        lock(&self.standby).is_open()
    }

    /// Opens or closes the standby uplinks when their time came.
    fn turn_standby(&self, core: &Arc<Core>) {
        let _relays = lock(&self.relays_mu);
        let _links = core.links_lock();
        let mut st = self.lock();
        if st.run.is_none() || !admits(core) {
            *lock(&self.standby) = StandbyGate::Idle;
            return;
        }
        let turn = lock(&self.standby).turn(self.opts.clock.now());
        match turn {
            None => return,
            Some(Turn::Open) => {
                let relays = self.held_back(core, &st);
                let names: Vec<&str> = relays.iter().map(|(u, _)| u.as_str()).collect();
                core.log(&format!(
                    "no primary relay uplink up for {}; opening the standby relays [{}]",
                    super::go_secs(STANDBY_OPEN_AFTER),
                    names.join(" ")
                ));
                for (u, source) in &relays {
                    if !st.slots.iter().any(|s| s.url == *u) {
                        self.add_slot_locked(core, &mut st, u, source);
                    }
                }
            }
            Some(Turn::Close) => {
                core.log("a primary relay uplink holds again; closing the standby relays");
                let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut st.slots)
                    .into_iter()
                    .partition(|s| s.standby);
                st.slots = kept;
                for s in gone {
                    s.retired.store(true, Ordering::SeqCst);
                    s.cancel.cancel();
                }
            }
        }
        self.reopen_locked(core, &mut st);
    }
}

/// Follows the gate until the stop: no timer runs while no relay stands by, or while nothing is due.
pub(super) async fn standby_loop(links: Arc<Links>, core: Arc<Core>, mut stop: StopSignal) {
    let clock = Arc::clone(&links.opts.clock);
    loop {
        let due = lock(&links.standby).due();
        let wait = async {
            match due {
                Some(at) => clock.sleep(at.saturating_duration_since(clock.now())).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = wait => links.turn_standby(&core),
            () = links.standby_changed.notified() => {}
            _ = stop.stopped() => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEC: Duration = Duration::from_secs(1);
    const DELAY: Duration = Duration::from_secs(37);

    #[test]
    fn standby_uplinks_follow_an_outage_with_hysteresis_on_both_sides() {
        let t0 = Instant::now();
        let mut g = StandbyGate::Closed;
        // a blip: down for 29 s, up for a moment, down again
        g.observe(t0, false, || DELAY);
        assert_eq!(g.turn(t0 + 29 * SEC), None);
        g.observe(t0 + 29 * SEC, true, || DELAY);
        assert_eq!(g.due(), None);
        g.observe(t0 + 30 * SEC, false, || DELAY);
        // a second report of the same outage does not start it over
        g.observe(t0 + 60 * SEC, false, || DELAY);
        assert_eq!(g.turn(t0 + 30 * SEC + DELAY - SEC), None);
        assert_eq!(g.turn(t0 + 30 * SEC + DELAY), Some(Turn::Open));
        assert!(g.is_open());

        // a primary that flaps for less than a minute closes nothing
        let t1 = t0 + 200 * SEC;
        g.observe(t1, true, || DELAY);
        assert_eq!(g.turn(t1 + 59 * SEC), None);
        g.observe(t1 + 59 * SEC, false, || DELAY);
        assert_eq!((g.due(), g.is_open()), (None, true));
        g.observe(t1 + 70 * SEC, true, || DELAY);
        assert_eq!(g.turn(t1 + 129 * SEC), None);
        assert_eq!(g.turn(t1 + 130 * SEC), Some(Turn::Close));
        assert!(!g.is_open());
        assert_eq!(g.turn(t1 + 900 * SEC), None);
    }

    #[test]
    fn an_idle_gate_hears_nothing() {
        let mut g = StandbyGate::Idle;
        g.observe(Instant::now(), false, || DELAY);
        assert_eq!(g, StandbyGate::Idle);
    }
}
