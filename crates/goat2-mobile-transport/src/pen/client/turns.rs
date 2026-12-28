//! When each leg of a path race may start: direct candidates at once, the caller's first relay after the direct head
//! start, its later relays after the first one's, fallback relays after both, and standby relays once every primary relay
//! failed or stayed silent for [`STANDBY_PRIMARY_FAILOVER_TIMEOUT`].

use crate::pen::direct_hints::LOAD_WAIT;
use crate::pen::pathrace::{
    CandidateKind, RaceCandidate, STANDBY_PRIMARY_FAILOVER_TIMEOUT, fallback_head_start,
    primary_head_start,
};
use crate::pen::standby_backoff::StandbyDial;
use crate::pen::wire::close_code;
use crate::svc::Cancel;
use goat2_pen_proto::relay_roles::RelayRole;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// What a leg does once its wait is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    Dial,
    /// The machine was offline on the standby relays a moment ago: the leg counts as offline without a dial.
    CoolingDown,
    /// The race was decided first.
    Over,
}

/// Legs that have not failed yet.
struct Countdown {
    left: AtomicUsize,
    /// Set once none is left, at once when there was none.
    all_failed: Cancel,
}

impl Countdown {
    fn new(legs: usize) -> Self {
        let all_failed = Cancel::new();
        if legs == 0 {
            all_failed.cancel();
        }
        Self {
            left: AtomicUsize::new(legs),
            all_failed,
        }
    }

    fn failed(&self) {
        if self.left.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.all_failed.cancel();
        }
    }
}

/// One race's schedule. Every signal stays set, so a leg that starts waiting late still sees it.
pub(super) struct Turns {
    head_start: Duration,
    decided: AtomicBool,
    over: Cancel,
    directs: Countdown,
    /// The primary relays the caller named.
    callers: Countdown,
    has_callers: bool,
    first_relay_failed: Cancel,
    /// Every relay that is not standby.
    primaries: Countdown,
    /// A primary relay answered 4404.
    primary_offline: AtomicBool,
}

fn is_caller(c: &RaceCandidate) -> bool {
    c.role == RelayRole::Primary
        && matches!(
            c.kind,
            CandidateKind::PrimaryRelay | CandidateKind::SecondaryRelay
        )
}

fn is_primary(c: &RaceCandidate) -> bool {
    c.role == RelayRole::Primary && c.kind != CandidateKind::Direct
}

impl Turns {
    pub(super) fn new(candidates: &[RaceCandidate], head_start: Duration) -> Self {
        let count = |of: fn(&RaceCandidate) -> bool| candidates.iter().filter(|c| of(c)).count();
        let callers = count(is_caller);
        Self {
            head_start,
            decided: AtomicBool::new(false),
            over: Cancel::new(),
            directs: Countdown::new(count(|c| c.kind == CandidateKind::Direct)),
            callers: Countdown::new(callers),
            has_callers: callers > 0,
            first_relay_failed: Cancel::new(),
            primaries: Countdown::new(count(is_primary)),
            primary_offline: AtomicBool::new(false),
        }
    }

    /// Ends the race for every leg but the caller's. False when it already ended.
    pub(super) fn decide(&self) -> bool {
        if self.decided.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.over.cancel();
        true
    }

    pub(super) fn is_decided(&self) -> bool {
        self.decided.load(Ordering::Acquire)
    }

    /// `c`'s leg failed with `code` (0 when it had none).
    pub(super) fn failed(&self, c: &RaceCandidate, code: u16) {
        if c.kind == CandidateKind::Direct {
            self.directs.failed();
            return;
        }
        if !is_primary(c) {
            return;
        }
        if c.kind == CandidateKind::PrimaryRelay {
            self.first_relay_failed.cancel();
        }
        if is_caller(c) {
            self.callers.failed();
        }
        if code == close_code::OFFLINE {
            self.primary_offline.store(true, Ordering::Release);
        }
        self.primaries.failed();
    }

    /// Waits for `d`, or until `early` or the race's end.
    async fn pause(&self, d: Duration, early: &Cancel) {
        if d.is_zero() {
            return;
        }
        tokio::select! {
            biased;
            () = self.over.canceled() => {}
            () = early.canceled() => {}
            () = tokio::time::sleep(d) => {}
        }
    }

    /// Waits for `c`'s turn. `standby` is the dial's view of the standby backoff.
    pub(super) async fn turn(&self, c: &RaceCandidate, standby: &StandbyDial) -> Turn {
        let no_direct = &self.directs.all_failed;
        if c.role == RelayRole::Standby {
            self.pause(self.head_start, no_direct).await;
            self.pause(STANDBY_PRIMARY_FAILOVER_TIMEOUT, &self.primaries.all_failed)
                .await;
            // Right after the app started the saved waits may still be on their way.
            self.pause(LOAD_WAIT, &standby.loaded()).await;
            if self.is_decided() {
                return Turn::Over;
            }
            return if standby.start(self.primary_offline.load(Ordering::Acquire)) {
                Turn::Dial
            } else {
                Turn::CoolingDown
            };
        }
        match c.kind {
            CandidateKind::Direct => {}
            CandidateKind::PrimaryRelay => self.pause(self.head_start, no_direct).await,
            CandidateKind::SecondaryRelay => {
                self.pause(self.head_start, no_direct).await;
                self.pause(primary_head_start(), &self.first_relay_failed)
                    .await;
            }
            CandidateKind::Fallback => {
                let early = if self.has_callers {
                    &self.callers.all_failed
                } else {
                    no_direct
                };
                self.pause(self.head_start + fallback_head_start(), early)
                    .await;
            }
        }
        if self.is_decided() {
            Turn::Over
        } else {
            Turn::Dial
        }
    }
}
