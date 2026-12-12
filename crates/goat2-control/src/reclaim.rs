//! Home takes leadership back (PRD home.md "원래 대장이 돌아옴"): once Home has been answering for
//! 5 minutes, the leader hands over with openraft's `transfer_leader`. If Home dropped out again
//! within the last 10 minutes, the leader waits (keepalived `preempt_delay` style, OKD default
//! 300 s).
//!
//! The policy is pure ([`HomeReclaim`]); `run_home_reclaim`, started by every
//! [`crate::ControlNode`], feeds it from the leader's metrics.

use std::collections::VecDeque;
use std::time::Duration;

use openraft::async_runtime::WatchReceiver;
use openraft::{Instant, ServerState};

use crate::store::StateMachineStore;
use crate::types::{NodeId, Raft};

/// Home must be steady this long before it leads again (PRD home.md 시간 값 "Home 되찾기").
pub const RECLAIM_STABLE: Duration = Duration::from_secs(5 * 60);
/// A drop of Home within this window postpones the hand-over.
pub const FLAP_WINDOW: Duration = Duration::from_secs(10 * 60);
/// How often the leader looks.
pub const RECLAIM_CHECK: Duration = Duration::from_secs(1);
/// After a hand-over attempt, a Home that is still ready is tried again within this window
/// without another 5 minutes: openraft gives a transfer one election timeout to complete
/// (openraft 0.10.1 `engine/handler/leader_handler/mod.rs:187`), and over a slow relay the
/// TransferLeader broadcast plus the vote round can miss it, after which the stand-in may win again.
pub const RETRY_WINDOW: Duration = Duration::from_secs(120);
/// Least time between two hand-over attempts (a failed one redirects writes for up to an election
/// timeout).
pub const RETRY_GAP: Duration = Duration::from_secs(20);

/// What the leader sees of Home at one look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeSeen {
    /// The Home voter this look is about.
    pub home: NodeId,
    /// The leader's term: a new term (even on the same node) starts the count again.
    pub term: u64,
    /// Home acknowledged a heartbeat or append within the ack window: it answers.
    pub answering: bool,
    /// Home has every entry the leader has, and answered within the last two heartbeats: a
    /// hand-over now cannot stall on it.
    pub ready: bool,
}

/// Where handing the lead back to Home stands, as the leader sees it (Settings > Home).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HandBack {
    /// Home does not answer this leader.
    WaitingForHome,
    /// Home answers and is catching up on the log.
    CatchingUp,
    /// Home is caught up and steady; it leads again after `remaining_ms` more (at 0 it still waits
    /// until it has every entry and answered within two heartbeats).
    Steady { steady_ms: u64, remaining_ms: u64 },
    /// Home dropped out recently: the hand-back waits at least `remaining_ms`, the later of the
    /// flap hold's end and the 5 steady minutes counted from now.
    FlapHold { remaining_ms: u64 },
    /// The lead was handed to Home; quick retries may follow for up to 2 minutes
    /// ([`RETRY_WINDOW`]) while it takes over.
    Handing,
}

/// Leader-side memory of how Home has been doing in this term.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HomeReclaim {
    about: Option<(NodeId, u64)>,
    steady_since: Option<Duration>,
    drops: VecDeque<Duration>,
    /// Home answered at the previous look (a drop is answering -> not answering, caught up or not).
    answering: bool,
    /// The Home last handed to, when, and until when a still-ready Home is tried again.
    retry: Option<(NodeId, Duration, Duration)>,
}

impl HomeReclaim {
    /// One look at `now` (any monotonic clock). Returns true when the leader should hand over now.
    ///
    /// Only Home not answering counts as a drop; lagging behind while answering does not (it only
    /// delays the hand-over until Home is `ready`). Home being off when this leader took over is
    /// the outage that made it leader and does not count; a drop after Home came back does, and
    /// holds the hand-over for [`FLAP_WINDOW`].
    pub fn observe(&mut self, now: Duration, seen: HomeSeen) -> bool {
        if self.about != Some((seen.home, seen.term)) {
            let retry = self.retry.filter(|(home, _, _)| *home == seen.home);
            *self = Self {
                about: Some((seen.home, seen.term)),
                retry,
                ..Self::default()
            };
        }
        while self
            .drops
            .front()
            .is_some_and(|&d| now.saturating_sub(d) >= FLAP_WINDOW)
        {
            self.drops.pop_front();
        }
        if let Some((_, last, until)) = self.retry {
            if now >= until {
                self.retry = None;
            } else if !seen.answering && self.answering {
                // Home dropped out after the attempt: no more quick retries, the flap hold applies.
                self.retry = None;
                self.drops.push_back(now);
                self.steady_since = None;
                self.answering = false;
                return false;
            } else if !seen.answering {
                // Not acked yet in this term (a new leader's ack table starts empty, openraft
                // proposer/leader.rs:151): wait for the next look, keep the retry.
                return false;
            } else if seen.ready && self.drops.is_empty() && now.saturating_sub(last) >= RETRY_GAP {
                return true;
            }
        }
        if self.answering && !seen.answering {
            self.drops.push_back(now);
        }
        self.answering = seen.answering;
        if !seen.answering {
            self.steady_since = None;
        } else if self.steady_since.is_none() && seen.ready {
            // The 5 minutes start once Home has caught up (PRD home.md: catch up, then 5 minutes
            // stable) and keep running through ordinary lag while it answers.
            self.steady_since = Some(now);
        }
        let steady = self
            .steady_since
            .is_some_and(|s| now.saturating_sub(s) >= RECLAIM_STABLE);
        steady && self.drops.is_empty() && seen.ready
    }

    /// The leader asked openraft to hand over to Home at `now`: start the retry window, or keep
    /// the deadline of the one already running, so retries end within [`RETRY_WINDOW`] of the
    /// first attempt.
    pub fn transferred(&mut self, now: Duration) {
        let home = self.about.map(|(home, _)| home);
        let until = match self.retry {
            Some((h, _, until)) if Some(h) == home => until,
            _ => now + RETRY_WINDOW,
        };
        // Keep what was last seen in this term: a drop on the next look still counts as one.
        let (about, answering) = (self.about, self.answering);
        *self = Self {
            about,
            answering,
            ..Self::default()
        };
        self.retry = home.map(|home| (home, now, until));
    }

    /// Where the hand-back stands after the last look at `now`.
    pub fn progress(&self, now: Duration) -> HandBack {
        let ms = |d: Duration| d.as_millis() as u64;
        if self.retry.is_some() {
            return HandBack::Handing;
        }
        if !self.answering {
            return HandBack::WaitingForHome;
        }
        if let Some(&last) = self.drops.back() {
            let flap_left = FLAP_WINDOW.saturating_sub(now.saturating_sub(last));
            let stable_left = match self.steady_since {
                Some(since) => RECLAIM_STABLE.saturating_sub(now.saturating_sub(since)),
                None => RECLAIM_STABLE,
            };
            return HandBack::FlapHold {
                remaining_ms: ms(flap_left.max(stable_left)),
            };
        }
        match self.steady_since {
            None => HandBack::CatchingUp,
            Some(since) => {
                let steady = now.saturating_sub(since);
                HandBack::Steady {
                    steady_ms: ms(steady),
                    remaining_ms: ms(RECLAIM_STABLE.saturating_sub(steady)),
                }
            }
        }
    }

    /// Not leading, or no Home to hand to, at this look: the steady count stops; a pending retry
    /// stays (a failed hand-over passes through a moment without a leader).
    pub fn reset(&mut self) {
        let retry = self.retry;
        *self = Self {
            retry,
            ..Self::default()
        };
    }
}

/// Runs for the life of a node; acts only while this node leads and Home is another voter.
/// While it does not (a follower, Home leading itself, no Home set) it sleeps until the node's
/// metrics change in a way that could start a hand-back ([`hand_back_inputs`]), and looks at most
/// once per [`RECLAIM_CHECK`] (Perf-R8: an idle record no longer wakes it every second).
///
/// `ack_within` decides "answering": the election timeout plus two heartbeats (an ack's age
/// sawtooths up to one heartbeat plus a round trip, and over a relay plus the 1 s look, so a
/// tighter bound counts ordinary jitter as a drop and holds the hand-over for 10 minutes).
/// "ready" needs an ack within two heartbeats. openraft
/// redirects writes while a transfer is pending and elects anew if it times out, so a Home that
/// vanishes right after its last ack costs one election, not a stuck record.
pub(crate) async fn run_home_reclaim(
    id: NodeId,
    raft: Raft,
    state: StateMachineStore,
    ack_within: Duration,
    heartbeat: Duration,
    progress: tokio::sync::watch::Sender<Option<HandBack>>,
    looks: std::sync::Arc<std::sync::atomic::AtomicU64>,
) {
    let start = tokio::time::Instant::now();
    let mut policy = HomeReclaim::default();
    let mut metrics = raft.metrics();
    let mut tick = tokio::time::interval(RECLAIM_CHECK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        // Marked seen before the look, so a change during it wakes the wait below.
        let inputs = hand_back_inputs(&metrics.borrow_and_update());
        looks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(seen) = look(id, &raft, &state, ack_within, heartbeat).await else {
            policy.reset();
            progress.send_if_modified(|p| p.take().is_some());
            // Heartbeats and replication progress change the metrics too: wait for a change of
            // what decides whether there is a hand-back to follow.
            loop {
                if metrics.changed().await.is_err() {
                    return;
                }
                if hand_back_inputs(&metrics.borrow_and_update()) != inputs {
                    break;
                }
            }
            continue;
        };
        let hand_over = policy.observe(start.elapsed(), seen);
        if hand_over {
            policy.transferred(start.elapsed());
        }
        progress.send_replace(Some(policy.progress(start.elapsed())));
        if hand_over {
            let _ = raft.trigger().transfer_leader(seen.home).await;
        }
    }
}

async fn look(
    id: NodeId,
    raft: &Raft,
    state: &StateMachineStore,
    ack_within: Duration,
    heartbeat: Duration,
) -> Option<HomeSeen> {
    let machine = state.read(|s| s.home.clone()).await?;
    let home = voter_for(raft, &machine)?;
    let m = raft.metrics().borrow_watched().clone();
    if m.state != ServerState::Leader || home == id {
        return None;
    }
    let matched = m
        .replication
        .as_ref()
        .and_then(|r| r.get(&home).cloned().flatten())
        .map(|id| id.index());
    let ack_age = m
        .heartbeat
        .as_ref()
        .and_then(|h| h.get(&home).cloned().flatten())
        .map(|t| t.elapsed());
    let answering = ack_age.is_some_and(|a| a < ack_within);
    let fresh = ack_age.is_some_and(|a| a < heartbeat * 2);
    let ready = fresh && matched.is_some() && matched >= m.last_log_index;
    Some(HomeSeen {
        home,
        term: m.current_term,
        answering,
        ready,
    })
}

/// What [`look`] depends on that only a metrics change can change: this node's role, who leads,
/// the voters, and the applied log (Home is set by an applied entry).
type HandBackInputs = (
    ServerState,
    Option<NodeId>,
    Option<openraft::type_config::alias::LogIdOf<crate::types::TypeConfig>>,
    Option<openraft::type_config::alias::LogIdOf<crate::types::TypeConfig>>,
);

fn hand_back_inputs(m: &openraft::RaftMetrics<crate::types::TypeConfig>) -> HandBackInputs {
    (
        m.state,
        m.current_leader,
        *m.membership_config.log_id(),
        m.last_applied,
    )
}

/// A machine as a voter id (its `BasicNode.addr` is the machine id).
fn voter_for(raft: &Raft, machine: &str) -> Option<NodeId> {
    let m = raft.metrics().borrow_watched().clone();
    let membership = m.membership_config.membership();
    let id = membership
        .nodes()
        .find(|(_, n)| n.addr == machine)
        .map(|(id, _)| *id)?;
    membership.voter_ids().any(|v| v == id).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn seen(home: NodeId, term: u64, answering: bool) -> HomeSeen {
        HomeSeen {
            home,
            term,
            answering,
            ready: answering,
        }
    }

    fn run(p: &mut HomeReclaim, from: u64, to: u64, s: HomeSeen) -> Option<u64> {
        (from..to).find(|&t| p.observe(S * t as u32, s))
    }

    #[test]
    fn progress_reports_each_stage_of_the_hand_back() {
        let mut p = HomeReclaim::default();
        p.observe(Duration::ZERO, seen(1, 1, false));
        assert_eq!(p.progress(Duration::ZERO), HandBack::WaitingForHome);
        let lagging = HomeSeen {
            ready: false,
            ..seen(1, 1, true)
        };
        p.observe(S, lagging);
        assert_eq!(p.progress(S), HandBack::CatchingUp);
        p.observe(S * 2, seen(1, 1, true));
        assert_eq!(
            p.progress(S * 62),
            HandBack::Steady {
                steady_ms: 60_000,
                remaining_ms: 240_000
            }
        );
        p.observe(S * 63, seen(1, 1, false));
        assert_eq!(p.progress(S * 63), HandBack::WaitingForHome);
        p.observe(S * 64, seen(1, 1, true));
        assert_eq!(
            p.progress(S * 64),
            HandBack::FlapHold {
                remaining_ms: 599_000
            }
        );
        p.transferred(S * 65);
        assert_eq!(p.progress(S * 65), HandBack::Handing);
    }

    #[test]
    fn home_leads_again_after_five_steady_minutes() {
        let mut p = HomeReclaim::default();
        assert_eq!(run(&mut p, 0, 60, seen(1, 2, false)), None, "home off");
        assert_eq!(
            run(&mut p, 60, 1000, seen(1, 2, true)),
            Some(360),
            "back at 60 s, steady 300 s"
        );
    }

    #[test]
    fn a_drop_after_coming_back_waits_out_the_flap_window() {
        let mut p = HomeReclaim::default();
        run(&mut p, 0, 10, seen(1, 2, false));
        assert_eq!(run(&mut p, 10, 130, seen(1, 2, true)), None);
        assert_eq!(
            run(&mut p, 130, 140, seen(1, 2, false)),
            None,
            "drops again at 130 s"
        );
        // Steady again from 140 s: 5 minutes would be 440 s, but the drop holds until 730 s.
        assert_eq!(run(&mut p, 140, 2000, seen(1, 2, true)), Some(730));
    }

    #[test]
    fn lagging_while_answering_is_not_a_drop() {
        let mut p = HomeReclaim::default();
        let lagging = HomeSeen {
            home: 1,
            term: 2,
            answering: true,
            ready: false,
        };
        // Answering from 0 s but often behind: the clock keeps running, no flap hold.
        for t in 0..400u32 {
            let s = if t % 3 == 0 {
                lagging
            } else {
                seen(1, 2, true)
            };
            if p.observe(S * t, s) {
                assert!(t >= 300 && t % 3 != 0, "hands over at {t}");
                return;
            }
        }
        panic!("never handed over");
    }

    #[test]
    fn another_home_or_a_new_term_starts_over() {
        let mut p = HomeReclaim::default();
        assert_eq!(run(&mut p, 0, 299, seen(1, 2, true)), None);
        // Home changed to voter 3 a second before the deadline: its own 5 minutes start now.
        assert_eq!(run(&mut p, 299, 2000, seen(3, 2, true)), Some(599));
        let mut p = HomeReclaim::default();
        assert_eq!(run(&mut p, 0, 299, seen(1, 2, true)), None);
        assert_eq!(
            run(&mut p, 299, 2000, seen(1, 3, true)),
            Some(599),
            "re-elected: new term"
        );
    }

    #[test]
    fn not_ready_at_the_deadline_waits_for_ready() {
        let mut p = HomeReclaim::default();
        let behind = HomeSeen {
            home: 1,
            term: 2,
            answering: true,
            ready: false,
        };
        assert_eq!(run(&mut p, 0, 10, seen(1, 2, true)), None, "caught up at 0");
        assert_eq!(
            run(&mut p, 10, 320, behind),
            None,
            "lagging again: the clock runs"
        );
        assert!(p.observe(S * 320, seen(1, 2, true)));
    }

    #[test]
    fn failed_hand_overs_are_retried_for_two_minutes_after_the_first() {
        let mut p = HomeReclaim::default();
        let mut attempts = Vec::new();
        let mut term = 2;
        for t in 0..1000u32 {
            if p.observe(S * t, seen(1, term, true)) {
                attempts.push(t);
                p.transferred(S * t);
                p.reset(); // a moment without a leader keeps the retry
                term += 1; // each failed transfer ends in a new election this node wins again
            }
        }
        // First at 300, then every 20 s until 2 minutes after the first; then a fresh 5 minutes
        // (from the next term's first ready look at 401) and a new 2-minute retry window.
        assert_eq!(
            attempts,
            vec![300, 320, 340, 360, 380, 400, 701, 721, 741, 761, 781, 801]
        );
    }

    #[test]
    fn home_dropping_after_an_attempt_gets_the_flap_hold() {
        let mut p = HomeReclaim::default();
        assert_eq!(run(&mut p, 0, 400, seen(1, 2, true)), Some(300));
        p.transferred(S * 300);
        assert_eq!(run(&mut p, 301, 310, seen(1, 3, true)), None);
        assert_eq!(
            run(&mut p, 310, 335, seen(1, 3, false)),
            None,
            "drops at 310"
        );
        // Back at 335: no quick retry; 5 minutes would be 635, the drop holds until 910.
        assert_eq!(run(&mut p, 335, 2000, seen(1, 3, true)), Some(910));
    }

    #[test]
    fn the_five_minutes_start_once_home_has_caught_up() {
        let mut p = HomeReclaim::default();
        let behind = HomeSeen {
            home: 1,
            term: 2,
            answering: true,
            ready: false,
        };
        assert_eq!(run(&mut p, 0, 400, behind), None);
        assert_eq!(run(&mut p, 400, 2000, seen(1, 2, true)), Some(700));
    }

    #[test]
    fn a_retry_does_not_carry_over_to_another_home() {
        let mut p = HomeReclaim::default();
        assert_eq!(run(&mut p, 0, 400, seen(1, 2, true)), Some(300));
        p.transferred(S * 300);
        assert_eq!(run(&mut p, 301, 2000, seen(3, 2, true)), Some(601));
    }

    #[test]
    fn drops_before_the_first_catch_up_still_hold_the_hand_over() {
        let mut p = HomeReclaim::default();
        let behind = HomeSeen {
            home: 1,
            term: 2,
            answering: true,
            ready: false,
        };
        assert_eq!(run(&mut p, 0, 80, behind), None);
        assert_eq!(
            run(&mut p, 80, 100, seen(1, 2, false)),
            None,
            "drops at 80 while behind"
        );
        // Ready from 100: 5 minutes would be 400, the drop holds until 680.
        assert_eq!(run(&mut p, 100, 2000, seen(1, 2, true)), Some(680));
    }

    #[test]
    fn a_new_term_without_an_ack_yet_keeps_the_quick_retry() {
        let mut p = HomeReclaim::default();
        assert_eq!(run(&mut p, 0, 400, seen(1, 2, true)), Some(300));
        p.transferred(S * 300);
        // New term after the failed transfer: the first look has no ack from Home yet.
        assert_eq!(run(&mut p, 301, 302, seen(1, 3, false)), None);
        assert_eq!(run(&mut p, 302, 400, seen(1, 3, true)), Some(320));
    }
}
