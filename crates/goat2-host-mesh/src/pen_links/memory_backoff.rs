//! Per-peer pacing of outbound memory sync.
//!
//! Every local write, connection and reconcile asks for a round with every bound peer, so a peer that cannot sync
//! would be dialed for each of them. Two rules keep that bounded:
//!
//! - A peer whose round failed waits 5 s, doubling up to 5 minutes. The row of failures belongs to the member and
//!   survives its connections. A new connection or a return from offline may cut the wait short, because the reason
//!   for the failures may be gone, but only once per 5 minutes, and a try that fails continues the row. So a machine
//!   that comes back is dialed at once and a flapping one still gets a bounded number of dials.
//! - A peer that answered that its sync is off, or refused us with a plain 403, is parked and tried once an hour.
//!   Reconnects and offline times say nothing about its setting, so they do not end the park. When it turns sync on it
//!   dials us, which does. The hourly try is for a peer that cannot reach us. A try that does not reach the peer is
//!   repeated after 5 minutes, and one that it accepts ends the park, whatever becomes of the round.
//!
//! Joining the mesh again and a person asking end both. An authorized memory session the peer opens to us ends a park.
//! It also cuts an ordinary wait short, at most once per 5 minutes, because a peer that reaches us may still be out of
//! our reach. This allowance is separate from the one above: Pen often returns before GOAT does, and the dial at that
//! moment has already used the other one.
use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use goat2_contracts::MemorySyncPeerState;
use tokio::time::Instant;

pub(super) const FIRST: Duration = Duration::from_secs(5);
pub(super) const CAP: Duration = Duration::from_secs(300);
/// How often a parked peer is tried.
pub(super) const PARKED: Duration = Duration::from_secs(3_600);

/// The member incarnation and connection a round runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Incarnation {
    pub(super) member_gen: u64,
    pub(super) conn_gen: u64,
}

/// The time on both clocks. The monotonic one can stop while the machine sleeps, and the wall clock can be set back.
#[derive(Clone, Copy, Debug)]
pub(super) struct Now {
    pub(super) awake: Instant,
    pub(super) wall: SystemTime,
}

impl Now {
    pub(super) fn read() -> Self {
        Self {
            awake: Instant::now(),
            wall: SystemTime::now(),
        }
    }
}

impl std::ops::Add<Duration> for Now {
    type Output = Self;

    fn add(self, d: Duration) -> Self {
        Self {
            awake: self.awake + d,
            wall: self.wall + d,
        }
    }
}

/// What the peer's row in the app shows while it waits.
pub(super) type Shown = (MemorySyncPeerState, String);

struct Wait {
    at: Incarnation,
    failures: u32,
    /// The wall clock counts only for a park, which is long enough for sleep to matter: it is over as soon as either
    /// clock gets there, so a wall clock set back cannot make it longer.
    until: Now,
    /// The peer was seen offline since its last dial.
    was_offline: bool,
    /// When a new connection or a return last cut the wait short.
    cut_short: Option<Instant>,
    /// When a session the peer opened to us last did.
    cut_by_session: Option<Instant>,
    parked: bool,
    /// The refusal of a parked peer, or the last failure.
    row: Shown,
    /// An offline time may have replaced [Self::row] in the app.
    row_lost: bool,
}

/// What a round may do with a peer now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Turn {
    Dial,
    /// Wait this long. The row is set when the app has to show it again.
    Wait(Duration, Option<Shown>),
}

#[derive(Default)]
pub(super) struct MemorySyncBackoff(HashMap<String, Wait>);

/// The wait after the `failures`-th failure in a row: 5 s, 10 s, 20 s, ... capped at [CAP].
pub(super) fn delay(failures: u32) -> Duration {
    FIRST
        .saturating_mul(1 << failures.saturating_sub(1).min(16))
        .min(CAP)
}

/// Whether a wait may be cut short again after `last`.
fn may_cut(last: Option<Instant>, now: Now) -> bool {
    last.is_none_or(|last| now.awake >= last + CAP)
}

impl MemorySyncBackoff {
    pub(super) fn turn(&mut self, node: &str, at: Incarnation, now: Now) -> Turn {
        self.forget_older(node, at);
        let Some(wait) = self.0.get_mut(node) else {
            return Turn::Dial;
        };
        let mut left = wait.until.awake.saturating_duration_since(now.awake);
        if wait.parked {
            let wall_left = wait.until.wall.duration_since(now.wall);
            left = left.min(wall_left.unwrap_or_default());
        }
        let new_contact = wait.was_offline || wait.at.conn_gen != at.conn_gen;
        let cut = !left.is_zero() && new_contact && !wait.parked && may_cut(wait.cut_short, now);
        if cut {
            wait.cut_short = Some(now.awake);
        }
        if cut || left.is_zero() {
            // Cleared before the dial, so going offline while it runs still counts.
            wait.was_offline = false;
            return Turn::Dial;
        }
        let row_lost = std::mem::take(&mut wait.row_lost);
        Turn::Wait(left, row_lost.then(|| wait.row.clone()))
    }

    /// Records a failed round. Returns how many failed in a row, and for a peer that stays parked the refusal its row
    /// keeps showing: a try that did not reach it says nothing new about its setting.
    pub(super) fn failed(
        &mut self,
        node: &str,
        at: Incarnation,
        now: Now,
        error: &str,
    ) -> (u32, Option<Shown>) {
        let row = (MemorySyncPeerState::Error, error.to_owned());
        let wait = self.dialed(node, at, now, row.clone());
        wait.failures = wait.failures.saturating_add(1);
        if wait.parked {
            wait.until = now + CAP;
            return (wait.failures, Some(wait.row.clone()));
        }
        wait.row = row;
        wait.until = now + delay(wait.failures);
        (wait.failures, None)
    }

    /// Parks a peer that refused, and returns whether it was not parked before.
    pub(super) fn refused(
        &mut self,
        node: &str,
        at: Incarnation,
        now: Now,
        state: MemorySyncPeerState,
        reason: &str,
    ) -> bool {
        let row = (state, reason.to_owned());
        let wait = self.dialed(node, at, now, row.clone());
        wait.row = row;
        wait.until = now + PARKED;
        !std::mem::replace(&mut wait.parked, true)
    }

    pub(super) fn seen_offline(&mut self, node: &str) {
        if let Some(wait) = self.0.get_mut(node) {
            wait.was_offline = true;
            wait.row_lost = true;
        }
    }

    /// The peer opened an authorized memory session to us.
    pub(super) fn opened_to_us(&mut self, node: &str, now: Now) {
        self.end_park(node, "it opened a session to us");
        if let Some(wait) = self.0.get_mut(node)
            && now.awake < wait.until.awake
            && may_cut(wait.cut_by_session, now)
        {
            wait.cut_by_session = Some(now.awake);
            wait.until = now;
        }
    }

    /// Ends the peer's wait or park.
    pub(super) fn end(&mut self, node: &str, why: &str) {
        if self.0.remove(node).is_some_and(|wait| wait.parked) {
            // A warning like the line that parked it, so the default log shows both ends.
            tracing::warn!(target: "goat2_host_mesh::pen_links", node = %node, why, "memory sync tries this machine again");
        }
    }

    /// Ends the peer's park and leaves an ordinary wait alone.
    pub(super) fn end_park(&mut self, node: &str, why: &str) {
        if self.0.get(node).is_some_and(|wait| wait.parked) {
            self.end(node, why);
        }
    }

    fn forget_older(&mut self, node: &str, at: Incarnation) {
        let held = self.0.get(node);
        if held.is_some_and(|wait| wait.at.member_gen != at.member_gen) {
            self.end(node, "it joined again");
        }
    }

    fn dialed(&mut self, node: &str, at: Incarnation, now: Now, row: Shown) -> &mut Wait {
        self.forget_older(node, at);
        let wait = self.0.entry(node.to_owned()).or_insert(Wait {
            at,
            failures: 0,
            until: now,
            was_offline: false,
            cut_short: None,
            cut_by_session: None,
            parked: false,
            row,
            row_lost: false,
        });
        wait.at = at;
        wait.row_lost = false;
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Incarnation = Incarnation {
        member_gen: 1,
        conn_gen: 2,
    };
    const RECONNECTED: Incarnation = Incarnation { conn_gen: 3, ..AT };
    const REJOINED: Incarnation = Incarnation {
        member_gen: 4,
        conn_gen: 0,
    };

    #[test]
    fn delay_doubles_from_five_seconds_and_caps_at_five_minutes() {
        let seconds: Vec<u64> = (1..=8).map(|n| delay(n).as_secs()).collect();
        assert_eq!(seconds, [5, 10, 20, 40, 80, 160, 300, 300]);
        assert_eq!(delay(u32::MAX), CAP);
    }

    const OFF: MemorySyncPeerState = MemorySyncPeerState::Disabled;

    fn fail(backoff: &mut MemorySyncBackoff, at: Incarnation, now: Now) -> u32 {
        backoff.failed("peer", at, now, "no answer").0
    }

    fn waits(d: Duration) -> Turn {
        Turn::Wait(d, None)
    }

    #[test]
    fn a_failed_peer_waits_and_a_new_connection_continues_its_row() {
        let now = Now::read();
        let mut backoff = MemorySyncBackoff::default();
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
        assert_eq!(fail(&mut backoff, AT, now), 1);
        assert_eq!(backoff.turn("peer", AT, now), waits(FIRST));
        assert_eq!(backoff.turn("other", AT, now), Turn::Dial, "per peer");
        let now = now + FIRST;
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
        assert_eq!(fail(&mut backoff, AT, now), 2);
        assert_eq!(backoff.turn("peer", RECONNECTED, now), Turn::Dial, "once");
        assert_eq!(fail(&mut backoff, RECONNECTED, now), 3);
        let again = Incarnation { conn_gen: 9, ..AT };
        assert_eq!(backoff.turn("peer", again, now), waits(4 * FIRST));
        backoff.seen_offline("peer");
        let error = (MemorySyncPeerState::Error, "no answer".to_owned());
        let shown_again = Turn::Wait(4 * FIRST, Some(error));
        assert_eq!(backoff.turn("peer", again, now), shown_again);
        assert_eq!(backoff.turn("peer", again, now), waits(4 * FIRST));
        assert_eq!(backoff.turn("peer", REJOINED, now), Turn::Dial);
        assert_eq!(fail(&mut backoff, REJOINED, now), 1, "a new row");
        backoff.end("peer", "test");
        assert_eq!(backoff.turn("peer", REJOINED, now), Turn::Dial);
    }

    #[test]
    fn a_wait_can_be_cut_short_again_after_five_minutes() {
        let mut now = Now::read();
        let mut backoff = MemorySyncBackoff::default();
        for _ in 0..8 {
            fail(&mut backoff, AT, now);
        }
        backoff.seen_offline("peer");
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
        now = now + Duration::from_secs(10);
        fail(&mut backoff, AT, now);
        backoff.seen_offline("peer");
        now = now + Duration::from_secs(289);
        assert!(matches!(backoff.turn("peer", AT, now), Turn::Wait(..)));
        now = now + Duration::from_secs(1);
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
    }

    #[test]
    fn a_park_outlives_connections_and_offline_times() {
        let now = Now::read();
        let mut backoff = MemorySyncBackoff::default();
        assert!(backoff.refused("peer", AT, now, OFF, "off"));
        assert_eq!(backoff.turn("peer", RECONNECTED, now), waits(PARKED));
        backoff.seen_offline("peer");
        let shown_again = Turn::Wait(PARKED, Some((OFF, "off".to_owned())));
        assert_eq!(backoff.turn("peer", RECONNECTED, now), shown_again);
        assert_eq!(backoff.turn("peer", RECONNECTED, now), waits(PARKED));
        let now = now + PARKED;
        assert_eq!(backoff.turn("peer", RECONNECTED, now), Turn::Dial);
        assert!(!backoff.refused("peer", RECONNECTED, now, OFF, "off"));
        assert_eq!(backoff.turn("peer", REJOINED, now), Turn::Dial);
        assert!(backoff.refused("peer", REJOINED, now, OFF, "off"));
    }

    #[test]
    fn a_try_that_misses_a_parked_peer_is_repeated_soon_and_an_accepted_one_ends_the_park() {
        let now = Now::read();
        let mut backoff = MemorySyncBackoff::default();
        backoff.refused("peer", AT, now, OFF, "off");
        let now = now + PARKED;
        let stays = Some((OFF, "off".to_owned()));
        assert_eq!(backoff.failed("peer", AT, now, "no answer"), (1, stays));
        assert_eq!(backoff.turn("peer", AT, now), waits(CAP), "still parked");
        let now = now + CAP;
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
        backoff.end_park("peer", "it accepted a session");
        assert_eq!(backoff.failed("peer", AT, now, "closed"), (1, None));
        assert_eq!(backoff.turn("peer", AT, now), waits(FIRST));
        backoff.end_park("peer", "test");
        let still = backoff.turn("peer", AT, now);
        assert_eq!(still, waits(FIRST), "an ordinary wait stays");
    }

    #[test]
    fn a_park_counts_sleep_and_a_clock_set_back_cannot_make_it_longer() {
        let start = Now::read();
        let mut backoff = MemorySyncBackoff::default();
        backoff.refused("peer", AT, start, OFF, "off");
        let minute = Duration::from_secs(60);
        let asleep = |wall: Duration| Now {
            awake: start.awake + minute,
            wall: start.wall + wall,
        };
        let left = backoff.turn("peer", AT, asleep(PARKED - minute));
        assert_eq!(left, waits(minute), "slept 58 minutes");
        assert_eq!(backoff.turn("peer", AT, asleep(PARKED)), Turn::Dial);
        let set_back = |awake: Duration| Now {
            awake: start.awake + awake,
            wall: start.wall - 24 * PARKED,
        };
        let left = backoff.turn("peer", AT, set_back(minute));
        assert_eq!(left, waits(PARKED - minute));
        assert_eq!(backoff.turn("peer", AT, set_back(PARKED)), Turn::Dial);
    }

    #[test]
    fn an_ordinary_wait_ignores_the_wall_clock() {
        let start = Now::read();
        let mut backoff = MemorySyncBackoff::default();
        fail(&mut backoff, AT, start);
        for wall in [start.wall + PARKED, start.wall - PARKED] {
            let now = Now { wall, ..start };
            assert_eq!(backoff.turn("peer", AT, now), waits(FIRST));
        }
    }
}
