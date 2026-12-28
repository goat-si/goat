//! Go's pure race planning (candidates, head starts), pinned by `pen/conformance-vectors/04-pathrace-selection.json`.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/pathrace/pathrace.go`.
//!
//! A temporary duplicate of the phone's `goat2_mobile_transport::pen::pathrace` plan (D3); gate X-2 moves it into `goat2-pen-proto` and removes the phone copy.
//!
//! Go keeps the plan inside `OpenPathsFallback`; this module holds every decision of it that does not wait on the
//! network, and [`super::runtime`] runs them. One difference from the phone copy is deliberate and Go's: fallback
//! relays join a race that has no relays of its own (Go `pathrace.go:239-245` takes them whatever `relays` holds).

use crate::conn::close_code;
use crate::limits::{
    DIRECT_HEAD_START, FALLBACK_HEAD_START, MAX_RELAY_WINNERS, PRIMARY_HEAD_START,
};
use goat2_pen_proto::relay_roles::RelayRoles;
use goat2_pen_proto::wire::relay_key;
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A path's role in a race.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathKind {
    /// A member's direct listener.
    Direct,
    /// The caller's first relay, the node's primary.
    PrimaryRelay,
    /// The caller's later relays.
    SecondaryRelay,
    /// An allowlisted relay the caller did not name.
    Fallback,
    /// A standby relay, named by the caller or not: dialed once every other relay failed or stayed silent.
    Standby,
}

impl PathKind {
    /// The vector name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::PrimaryRelay => "primary_relay",
            Self::SecondaryRelay => "secondary_relay",
            Self::Fallback => "fallback",
            Self::Standby => "standby",
        }
    }

    /// Whether the path is a primary relay the caller named.
    pub fn is_caller_relay(self) -> bool {
        matches!(self, Self::PrimaryRelay | Self::SecondaryRelay)
    }
}

/// One path of a race.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The URL dialed.
    pub url: String,
    /// Its role.
    pub kind: PathKind,
}

/// The paths of a race, each once: direct candidates by exact URL first, then relays and fallbacks by relay origin,
/// never a URL that is already a direct candidate (Go `pathrace.go:203-245`).
pub fn plan_candidates(
    direct: &[String],
    relays: &[String],
    fallback: &[String],
) -> Vec<Candidate> {
    plan_with_roles(direct, relays, fallback, &RelayRoles::default())
}

/// [`plan_candidates`] with the standby relays of `roles` told apart.
pub fn plan_with_roles(
    direct: &[String],
    relays: &[String],
    fallback: &[String],
    roles: &RelayRoles,
) -> Vec<Candidate> {
    let mut is_direct = HashSet::new();
    let mut out = Vec::new();
    for u in direct {
        if is_direct.insert(u.as_str()) {
            out.push(Candidate {
                url: u.clone(),
                kind: PathKind::Direct,
            });
        }
    }
    let mut taken = HashSet::new();
    let mut take = |u: &str| !is_direct.contains(u) && taken.insert(relay_key(u));
    let mut first = true;
    for u in relays {
        if take(u) {
            let kind = if roles.is_standby(u) {
                PathKind::Standby
            } else if std::mem::take(&mut first) {
                PathKind::PrimaryRelay
            } else {
                PathKind::SecondaryRelay
            };
            out.push(Candidate {
                url: u.clone(),
                kind,
            });
        }
    }
    for u in fallback {
        if take(u) {
            out.push(Candidate {
                url: u.clone(),
                kind: if roles.is_standby(u) {
                    PathKind::Standby
                } else {
                    PathKind::Fallback
                },
            });
        }
    }
    out
}

/// The waits of a race (Go's atomics `directHeadStart`, `primaryHeadStart`, `fallbackHeadStart`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadStarts {
    /// The relays' wait for the direct candidates.
    pub direct: Duration,
    /// The caller's later relays' wait for its first relay.
    pub primary: Duration,
    /// Fallback relays' wait for the caller's relays.
    pub fallback: Duration,
}

impl Default for HeadStarts {
    fn default() -> Self {
        Self {
            direct: DIRECT_HEAD_START,
            primary: PRIMARY_HEAD_START,
            fallback: FALLBACK_HEAD_START,
        }
    }
}

/// When each kind of path starts, at the latest, measured from the race's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    /// Direct candidates (always at once).
    pub direct: Duration,
    /// The caller's first relay.
    pub primary_relay: Duration,
    /// The caller's later relays.
    pub secondary_relay: Duration,
    /// Fallback relays (0 when none or when there are no caller relays: they wait for failures only).
    pub fallback: Duration,
}

/// The relays' wait for the direct candidates: none without direct candidates or after a relay won this node's last
/// race with them (Go `pathrace.go:249-257`).
pub fn direct_wait(h: &HeadStarts, has_direct: bool, relay_won_last: bool) -> Duration {
    if has_direct && !relay_won_last {
        h.direct
    } else {
        Duration::ZERO
    }
}

/// The nominal start times (Go `pathrace.go:324-393`).
pub fn schedule(
    h: &HeadStarts,
    relay_won_last: bool,
    has_direct: bool,
    relay_count: usize,
    has_fallback: bool,
) -> Schedule {
    let head = direct_wait(h, has_direct, relay_won_last);
    Schedule {
        direct: Duration::ZERO,
        primary_relay: head,
        secondary_relay: if relay_count > 1 {
            head + h.primary
        } else {
            head
        },
        fallback: if has_fallback && relay_count > 0 {
            head + h.fallback
        } else {
            Duration::ZERO
        },
    }
}

/// Nodes whose last race with direct candidates was won by a relay: their next race starts the relays together with
/// the direct candidates (Go `relayWinners`, bounded by [`MAX_RELAY_WINNERS`]; past it the oldest is forgotten).
#[derive(Debug, Clone, Default)]
pub struct RelayWinnerCache {
    inner: Arc<Mutex<Winners>>,
}

#[derive(Debug, Default)]
struct Winners {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl RelayWinnerCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Winners> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether a relay won `node_id`'s last race with direct candidates.
    pub fn relay_won_last(&self, node_id: &str) -> bool {
        self.lock().set.contains(node_id)
    }

    /// Records who won a race with direct candidates.
    pub fn note_winner(&self, node_id: &str, relay_won: bool) {
        let mut w = self.lock();
        if !relay_won {
            if w.set.remove(node_id) {
                w.order.retain(|n| n != node_id);
            }
            return;
        }
        if w.set.contains(node_id) {
            return;
        }
        while w.set.len() >= MAX_RELAY_WINNERS {
            match w.order.pop_front() {
                Some(old) => {
                    w.set.remove(&old);
                }
                None => break,
            }
        }
        w.set.insert(node_id.to_owned());
        w.order.push_back(node_id.to_owned());
    }

    /// Forgets one node (its own direct listener came on).
    pub fn forget_node(&self, node_id: &str) {
        self.note_winner(node_id, false);
    }

    /// Forgets every node.
    pub fn forget_all(&self) {
        let mut w = self.lock();
        w.set.clear();
        w.order.clear();
    }

    /// The nodes held.
    pub fn len(&self) -> usize {
        self.lock().set.len()
    }

    /// Whether none is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// How one path's handshake failed before its message 2 verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartFailure {
    /// The link closed with a code before message 2.
    Closed(u16),
    /// Message 2 did not verify here (may be a relay's forgery, Go `session.ErrBadMessage2`).
    BadMessage2,
    /// The node's explained refusal, read from a message 2 that verified (Go `session.RefusedError`).
    Refused(String),
    /// Anything else.
    Other,
}

/// A close only the node sends: 4401, or 4400 from the far side (Go `pathrace.NodeRefused`).
pub fn node_refused(f: &StartFailure) -> bool {
    matches!(f, StartFailure::Closed(c) if *c == close_code::NOT_ADMITTED || *c == close_code::CRYPTO)
}

/// Whether a path's failure ends the whole race: the node's close on a relay, or its explained refusal on any path. A
/// direct address comes from a record and may be stale or another host, so its close never ends the race
/// (Go `pathrace.go:426-430`).
pub fn ends_race(kind: PathKind, f: &StartFailure) -> bool {
    (node_refused(f) && kind != PathKind::Direct) || matches!(f, StartFailure::Refused(_))
}

/// The error a race without a winner reports, from its relays' failures in arrival order (Go `pathrace.go:515-536`):
/// the first handshake failure, else the last 4404, else the last failure; direct failures never count.
#[derive(Debug, Clone, Default)]
pub struct FailureTally<E: Clone> {
    handshake: Option<E>,
    offline: Option<E>,
    last: Option<E>,
}

impl<E: Clone> FailureTally<E> {
    /// An empty tally.
    pub fn new() -> Self {
        Self {
            handshake: None,
            offline: None,
            last: None,
        }
    }

    /// Counts one relay's failure: its close code and whether its socket connected (a handshake failure).
    pub fn add(&mut self, code: u16, handshake: bool, err: E) {
        if code == close_code::OFFLINE {
            self.offline = Some(err.clone());
        } else if handshake && self.handshake.is_none() {
            self.handshake = Some(err.clone());
        }
        self.last = Some(err);
    }

    /// The reported failure; `None` when only direct candidates ran (Go `ErrDirectFailed`).
    pub fn into_error(self) -> Option<E> {
        self.handshake.or(self.offline).or(self.last)
    }
}

/// One event of the pure race evaluator (the vector's transition cases).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RaceEvent {
    /// A direct candidate won.
    DirectWin,
    /// A relay won.
    RelayWin,
    /// A direct candidate closed with a code before message 2.
    DirectClose(u16),
    /// A relay closed with a code before message 2.
    RelayClose(u16),
    /// The node's explained refusal on a path.
    ExplainedRefusal(PathKind, String),
    /// Message 2 failed to verify on a relay.
    BadMessage2,
    /// A direct winner's confirmation failed.
    DirectConfirmFail,
    /// The caller gave up before confirming.
    CancelBeforeConfirm,
    /// The caller gave up after confirming.
    CancelAfterConfirm,
    /// The node's winner was forgotten.
    ForgetNode,
    /// Every winner was forgotten.
    ForgetAll,
}

/// The evaluator's outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaceOutcome {
    /// Still running.
    Continue,
    /// A direct path won.
    Direct,
    /// A relay won.
    Relay,
    /// The node refused.
    Refused,
    /// A direct winner failed after its handshake: the caller tries the relays (Go `DirectPathError`).
    RetryRelayOnly,
    /// The caller gave up.
    Canceled,
}

/// Runs `events` through the decisions of [`ends_race`] and the winner cache for one node with direct candidates:
/// (outcome, relay won last, the race ended at once).
pub fn evaluate(initial_relay_won_last: bool, events: &[RaceEvent]) -> (RaceOutcome, bool, bool) {
    let node = "node";
    let winners = RelayWinnerCache::new();
    winners.note_winner(node, initial_relay_won_last);
    let mut outcome = RaceOutcome::Continue;
    for ev in events {
        let failure = match ev {
            RaceEvent::ForgetNode => {
                winners.forget_node(node);
                continue;
            }
            RaceEvent::ForgetAll => {
                winners.forget_all();
                continue;
            }
            RaceEvent::DirectWin | RaceEvent::RelayWin => {
                let relay = *ev == RaceEvent::RelayWin;
                winners.note_winner(node, relay);
                outcome = if relay {
                    RaceOutcome::Relay
                } else {
                    RaceOutcome::Direct
                };
                continue;
            }
            RaceEvent::DirectConfirmFail => {
                outcome = RaceOutcome::RetryRelayOnly;
                continue;
            }
            RaceEvent::CancelBeforeConfirm | RaceEvent::CancelAfterConfirm => {
                return (RaceOutcome::Canceled, winners.relay_won_last(node), true);
            }
            RaceEvent::DirectClose(c) => (PathKind::Direct, StartFailure::Closed(*c)),
            RaceEvent::RelayClose(c) => (PathKind::PrimaryRelay, StartFailure::Closed(*c)),
            RaceEvent::ExplainedRefusal(k, why) => (*k, StartFailure::Refused(why.clone())),
            RaceEvent::BadMessage2 => (PathKind::PrimaryRelay, StartFailure::BadMessage2),
        };
        if ends_race(failure.0, &failure.1) {
            return (RaceOutcome::Refused, winners.relay_won_last(node), true);
        }
    }
    (outcome, winners.relay_won_last(node), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn a_relay_named_under_two_spellings_is_raced_once_and_a_direct_url_stays_direct() {
        // Go relay_origin_test.go: wss://host and https://host:443/ are one relay; a direct candidate on the relay's
        // host is still a path of its own.
        let got = plan_candidates(
            &s(&["ws://relay.example"]),
            &s(&["https://relay.example:443/", "wss://relay.example"]),
            &[],
        );
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].kind, PathKind::PrimaryRelay);
    }

    #[test]
    fn fallbacks_join_a_race_without_relays_as_go_does() {
        let got = plan_candidates(&s(&["ws://10.0.0.5:1"]), &[], &s(&["https://f.example"]));
        assert_eq!(
            got.iter().map(|c| c.kind).collect::<Vec<_>>(),
            [PathKind::Direct, PathKind::Fallback]
        );
    }

    #[test]
    fn relay_winners_are_bounded_and_forgotten_oldest_first() {
        let w = RelayWinnerCache::new();
        for i in 0..=MAX_RELAY_WINNERS {
            w.note_winner(&i.to_string(), true);
        }
        assert_eq!(w.len(), MAX_RELAY_WINNERS);
        assert!(!w.relay_won_last("0"));
        assert!(w.relay_won_last(&MAX_RELAY_WINNERS.to_string()));
        w.note_winner("1", false);
        assert!(!w.relay_won_last("1"));
    }

    #[test]
    fn the_failure_tally_prefers_handshake_then_offline_then_last() {
        let mut t = FailureTally::new();
        t.add(1006, false, "dial");
        t.add(4404, true, "offline");
        t.add(4429, true, "busy");
        t.add(1006, false, "late");
        assert_eq!(t.into_error(), Some("busy"));
        let mut t = FailureTally::new();
        t.add(1006, false, "dial");
        t.add(4404, true, "offline");
        t.add(1006, false, "late");
        assert_eq!(t.into_error(), Some("offline"));
        assert_eq!(FailureTally::<&str>::new().into_error(), None);
    }
}
