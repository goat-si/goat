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
//!   dials us, which does. The hourly try is for a peer that cannot reach us.
//!
//! Joining the mesh again and a person asking end both.
use std::collections::HashMap;
use std::time::Duration;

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

struct Park {
    state: MemorySyncPeerState,
    reason: String,
    /// The peer's row shows the refusal (an offline time replaces it).
    shown: bool,
}

struct Wait {
    at: Incarnation,
    failures: u32,
    until: Instant,
    /// The peer was seen offline since its last dial.
    was_offline: bool,
    /// When a new connection or a return last cut the wait short.
    cut_short: Option<Instant>,
    park: Option<Park>,
}

/// What a round may do with a peer now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Turn {
    Dial,
    Wait(Duration),
    /// Parked for this long. The state and reason are set when the peer's row has to show them again.
    Parked(Duration, Option<(MemorySyncPeerState, String)>),
}

#[derive(Default)]
pub(super) struct MemorySyncBackoff(HashMap<String, Wait>);

/// The wait after the `failures`-th failure in a row: 5 s, 10 s, 20 s, ... capped at [CAP].
pub(super) fn delay(failures: u32) -> Duration {
    FIRST
        .saturating_mul(1 << failures.saturating_sub(1).min(16))
        .min(CAP)
}

impl MemorySyncBackoff {
    pub(super) fn turn(&mut self, node: &str, at: Incarnation, now: Instant) -> Turn {
        self.forget_older(node, at);
        let Some(wait) = self.0.get_mut(node) else {
            return Turn::Dial;
        };
        let left = wait.until.saturating_duration_since(now);
        if left.is_zero() {
            return Turn::Dial;
        }
        if let Some(park) = &mut wait.park {
            let show = !std::mem::replace(&mut park.shown, true);
            return Turn::Parked(left, show.then(|| (park.state, park.reason.clone())));
        }
        let new_contact = wait.was_offline || wait.at.conn_gen != at.conn_gen;
        if new_contact && wait.cut_short.is_none_or(|last| now >= last + CAP) {
            wait.cut_short = Some(now);
            return Turn::Dial;
        }
        Turn::Wait(left)
    }

    /// Records a failed round and returns how many failed in a row. A parked peer that could not be reached stays
    /// parked: nothing new is known about its setting.
    pub(super) fn failed(&mut self, node: &str, at: Incarnation, now: Instant) -> u32 {
        let wait = self.dialed(node, at, now);
        wait.failures = wait.failures.saturating_add(1);
        let next = if wait.park.is_some() {
            PARKED
        } else {
            delay(wait.failures)
        };
        wait.until = now + next;
        wait.failures
    }

    /// Parks a peer that refused, and returns whether it was not parked before.
    pub(super) fn refused(
        &mut self,
        node: &str,
        at: Incarnation,
        now: Instant,
        state: MemorySyncPeerState,
        reason: &str,
    ) -> bool {
        let wait = self.dialed(node, at, now);
        wait.until = now + PARKED;
        let park = Park {
            state,
            reason: reason.to_owned(),
            shown: true,
        };
        wait.park.replace(park).is_none()
    }

    pub(super) fn seen_offline(&mut self, node: &str) {
        if let Some(wait) = self.0.get_mut(node) {
            wait.was_offline = true;
            if let Some(park) = &mut wait.park {
                park.shown = false;
            }
        }
    }

    /// Ends the peer's wait or park.
    pub(super) fn end(&mut self, node: &str, why: &str) {
        if self.0.remove(node).is_some_and(|wait| wait.park.is_some()) {
            // A warning like the line that parked it, so the default log shows both ends.
            tracing::warn!(target: "goat2_host_mesh::pen_links", node = %node, why, "memory sync tries this machine again");
        }
    }

    /// Ends the peer's park and leaves an ordinary wait alone.
    pub(super) fn end_park(&mut self, node: &str, why: &str) {
        if self.0.get(node).is_some_and(|wait| wait.park.is_some()) {
            self.end(node, why);
        }
    }

    fn forget_older(&mut self, node: &str, at: Incarnation) {
        let held = self.0.get(node);
        if held.is_some_and(|wait| wait.at.member_gen != at.member_gen) {
            self.end(node, "it joined again");
        }
    }

    fn dialed(&mut self, node: &str, at: Incarnation, now: Instant) -> &mut Wait {
        self.forget_older(node, at);
        let wait = self.0.entry(node.to_owned()).or_insert(Wait {
            at,
            failures: 0,
            until: now,
            was_offline: false,
            cut_short: None,
            park: None,
        });
        wait.at = at;
        wait.was_offline = false;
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

    #[test]
    fn a_failed_peer_waits_and_a_new_connection_continues_its_row() {
        let now = Instant::now();
        let mut backoff = MemorySyncBackoff::default();
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
        assert_eq!(backoff.failed("peer", AT, now), 1);
        assert_eq!(backoff.turn("peer", AT, now), Turn::Wait(FIRST));
        assert_eq!(backoff.turn("other", AT, now), Turn::Dial, "per peer");
        let now = now + FIRST;
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
        assert_eq!(backoff.failed("peer", AT, now), 2);
        assert_eq!(backoff.turn("peer", RECONNECTED, now), Turn::Dial, "once");
        assert_eq!(backoff.failed("peer", RECONNECTED, now), 3);
        let again = Incarnation { conn_gen: 9, ..AT };
        assert_eq!(backoff.turn("peer", again, now), Turn::Wait(4 * FIRST));
        backoff.seen_offline("peer");
        assert_eq!(backoff.turn("peer", again, now), Turn::Wait(4 * FIRST));
        assert_eq!(backoff.turn("peer", REJOINED, now), Turn::Dial);
        assert_eq!(backoff.failed("peer", REJOINED, now), 1, "a new row");
        backoff.end("peer", "test");
        assert_eq!(backoff.turn("peer", REJOINED, now), Turn::Dial);
    }

    #[test]
    fn a_wait_can_be_cut_short_again_after_five_minutes() {
        let mut now = Instant::now();
        let mut backoff = MemorySyncBackoff::default();
        for _ in 0..8 {
            backoff.failed("peer", AT, now);
        }
        backoff.seen_offline("peer");
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
        now += Duration::from_secs(10);
        backoff.failed("peer", AT, now);
        backoff.seen_offline("peer");
        now += Duration::from_secs(289);
        assert!(matches!(backoff.turn("peer", AT, now), Turn::Wait(_)));
        now += Duration::from_secs(1);
        assert_eq!(backoff.turn("peer", AT, now), Turn::Dial);
    }

    #[test]
    fn a_park_outlives_connections_offline_times_and_failed_tries() {
        let now = Instant::now();
        let mut backoff = MemorySyncBackoff::default();
        let off = MemorySyncPeerState::Disabled;
        assert!(backoff.refused("peer", AT, now, off, "off"));
        let parked = Turn::Parked(PARKED, None);
        assert_eq!(backoff.turn("peer", RECONNECTED, now), parked);
        backoff.seen_offline("peer");
        let shown_again = Turn::Parked(PARKED, Some((off, "off".to_owned())));
        assert_eq!(backoff.turn("peer", RECONNECTED, now), shown_again);
        assert_eq!(backoff.turn("peer", RECONNECTED, now), parked);
        let now = now + PARKED;
        assert_eq!(backoff.turn("peer", RECONNECTED, now), Turn::Dial);
        backoff.failed("peer", RECONNECTED, now);
        assert_eq!(backoff.turn("peer", RECONNECTED, now), parked);
        assert!(!backoff.refused("peer", RECONNECTED, now, off, "off"));
        assert_eq!(backoff.turn("peer", REJOINED, now), Turn::Dial);
        assert!(backoff.refused("peer", REJOINED, now, off, "off"));
        backoff.end_park("peer", "test");
        assert_eq!(backoff.turn("peer", REJOINED, now), Turn::Dial);
        backoff.failed("peer", REJOINED, now);
        backoff.end_park("peer", "test");
        assert_eq!(backoff.turn("peer", REJOINED, now), Turn::Wait(FIRST));
    }
}
