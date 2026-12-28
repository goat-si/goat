//! The relay board: every uplink slot (relay, state, source, last round trip) and the halt reason, as `status`,
//! `ls` and `watch.snapshot` show them. P2-A fills it from the zero-relay gate; P2-C's [`LinkDriver`] moves each
//! slot's state. One `std::sync::Mutex` (Go's `upMu`), never held across an `.await`.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/daemon.go` (`relayStates`, `uplinkState`,
//! `publishRelaysLocked`, `listsHeldRelays`, `stopUplinks`) and `relayrecovery.go:263` (`sourceRank`).
//!
//! [`LinkDriver`]: super::ports::LinkDriver

use std::sync::Mutex;

use goat2_pen_proto::control::reply::RelayState;
use goat2_pen_proto::control::snapshot::SnapshotRelay;

/// A relay relay recovery learned (`relaySourceLearned`).
pub const SOURCE_LEARNED: &str = "learned";
/// A relay of this build relay recovery fell back to (`relaySourceFallback`).
pub const SOURCE_FALLBACK: &str = "fallback";

/// The uplink state of a standby relay while no uplink to it runs.
pub const UPLINK_STANDBY: &str = "standby";

/// Halt reasons the node itself sets.
pub mod halt {
    /// The zero-relay gate is closed: signed out and nobody meant to reach this node.
    pub const ANONYMOUS: &str = "anonymous";
    /// The daemon stopped (terminal).
    pub const STOPPED: &str = "stopped";
    /// The node left its mesh (terminal).
    pub const LEFT: &str = "left";
    /// Rust only: the D7a fail-closed state (only a terminal halt replaces it).
    pub const FAIL_CLOSED: &str = "fail-closed";
    /// A running or interrupted account deletion holds the relay uplinks (`deletionHolds`, `daemon.go:841-848`).
    pub const ACCOUNT_DELETED: &str = "account-deleted";
}

/// One uplink.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Slot {
    pub url: String,
    /// "" for a configured relay, else [`SOURCE_LEARNED`] or [`SOURCE_FALLBACK`].
    pub source: String,
    /// connecting, up, replaced, parked or [`UPLINK_STANDBY`].
    pub uplink: String,
    /// Last round trip in ms (0: none measured) and when, Unix ms.
    pub rtt_ms: i64,
    pub rtt_at: i64,
}

#[derive(Debug, Default)]
struct Board {
    slots: Vec<Slot>,
    halted: String,
    /// Raised by every open, hold and halt: a driver report carrying an older generation is a retired slot's.
    generation: u64,
    /// `relayReachedUp` / `relayLastUp` (Go `setUplinkStateLocked`, `daemon.go:1012-1025`): a slot of the current
    /// plan (configured, learned or fallback, as Go's `slotConfigured` reads the current slot list) reached "up"
    /// during this run, and when one was last usable (it reached or left "up"). Latched at the transition, so an up that
    /// drops between two looks of the LAN advice (P2-F) still counts; a retired plan's report never reaches it.
    reached_up: bool,
    last_up: Option<std::time::Instant>,
}

/// The board.
#[derive(Debug, Default)]
pub struct RelayBoard(Mutex<Board>);

fn source_rank(source: &str) -> u8 {
    match source {
        SOURCE_LEARNED => 1,
        SOURCE_FALLBACK => 2,
        _ => 0,
    }
}

/// `listsHeldRelays`: a gate halt still lists the configured relays with the halt as their state.
pub fn lists_held_relays(halted: &str) -> bool {
    halted == halt::ANONYMOUS || halted == "signed-out"
}

fn terminal(halted: &str) -> bool {
    halted == halt::STOPPED || halted == halt::LEFT
}

impl RelayBoard {
    fn lock(&self) -> std::sync::MutexGuard<'_, Board> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Replaces every slot and clears the halt (`startUplinks` with the gate open); the new generation, or none when
    /// a terminal halt or the fail-closed state forbids it.
    pub fn open(&self, slots: Vec<Slot>) -> Option<u64> {
        let mut b = self.lock();
        if terminal(&b.halted) || b.halted == halt::FAIL_CLOSED {
            return None;
        }
        b.slots = slots;
        b.halted.clear();
        b.generation += 1;
        Some(b.generation)
    }

    /// Drops every slot and halts with `why` (`startUplinks` with the gate closed). A terminal or fail-closed halt
    /// stays.
    pub fn hold(&self, why: &str) {
        let mut b = self.lock();
        b.slots.clear();
        b.generation += 1;
        if !terminal(&b.halted) && b.halted != halt::FAIL_CLOSED {
            b.halted = why.to_owned();
        }
    }

    /// Drops every slot and halts with `why` only while no halt reason is set (Go's `startUplinks` with the gate
    /// closed, `if d.halted == "" { d.halted = "anonymous" }`, `daemon.go:835-840`): a halt already set (a sign-out,
    /// a deletion, a terminal one) keeps its reason.
    pub fn hold_if_open(&self, why: &str) {
        let mut b = self.lock();
        b.slots.clear();
        b.generation += 1;
        if b.halted.is_empty() {
            b.halted = why.to_owned();
        }
    }

    /// Clears the relay-reached latch (`d.relayReachedUp.Store(false); d.relayLastUp.Store(0)`, `account.go:1001-1002,
    /// 1021-1022`): after an account deletion starts or its hold is set, an uplink that was up before no longer counts
    /// for the LAN advice.
    pub fn clear_reached(&self) {
        let mut b = self.lock();
        b.reached_up = false;
        b.last_up = None;
    }

    /// `stopUplinks`: halts with `why` and keeps the slots for the listing; a terminal halt is never overwritten,
    /// and the fail-closed state only by a terminal one.
    pub fn halt(&self, why: &str) {
        let mut b = self.lock();
        b.generation += 1;
        if terminal(&b.halted) || (b.halted == halt::FAIL_CLOSED && !terminal(why)) {
            return;
        }
        b.halted = why.to_owned();
    }

    /// The halt reason ("" while the gate is open).
    pub fn halted(&self) -> String {
        self.lock().halted.clone()
    }

    /// The current generation.
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// Sets one slot's state (P2-C); false when the slot is not of `generation` or no slot serves `url`.
    pub fn set_uplink(&self, url: &str, generation: u64, state: &str) -> bool {
        let mut b = self.lock();
        if b.generation != generation {
            return false;
        }
        match b.slots.iter_mut().find(|s| s.url == url) {
            Some(s) => {
                let was_up = s.uplink == "up";
                s.uplink = state.to_owned();
                if state == "up" || was_up {
                    b.reached_up |= state == "up";
                    b.last_up = Some(std::time::Instant::now());
                }
                true
            }
            None => false,
        }
    }

    /// Whether a relay uplink of the current plan reached "up" during this run (latched at the transition).
    pub fn reached_up(&self) -> bool {
        self.lock().reached_up
    }

    /// When a relay uplink was last usable (reached or left "up"); none when never this run.
    pub fn last_up(&self) -> Option<std::time::Instant> {
        self.lock().last_up
    }

    /// Records one slot's round trip (P2-C); Go shows at least 1 ms. Ignored for another generation.
    pub fn set_rtt(&self, url: &str, generation: u64, rtt_ms: i64, at_ms: i64) {
        let mut b = self.lock();
        if b.generation != generation {
            return;
        }
        if let Some(s) = b.slots.iter_mut().find(|s| s.url == url) {
            s.rtt_ms = rtt_ms.max(1);
            s.rtt_at = at_ms;
        }
    }

    /// `relayStates`: every slot (the halt as its state while halted), or the configured relays for a gate halt
    /// with no slot; configured first.
    pub fn states(&self, configured: &[String]) -> Vec<RelayState> {
        let b = self.lock();
        let mut out: Vec<RelayState> = b
            .slots
            .iter()
            .map(|s| RelayState {
                url: s.url.clone(),
                uplink: if b.halted.is_empty() {
                    s.uplink.clone()
                } else {
                    b.halted.clone()
                },
                rtt_ms: s.rtt_ms,
                rtt_at: s.rtt_at,
                source: s.source.clone(),
            })
            .collect();
        if b.slots.is_empty() && lists_held_relays(&b.halted) {
            out.extend(configured.iter().map(|u| RelayState {
                url: u.clone(),
                uplink: b.halted.clone(),
                ..RelayState::default()
            }));
        }
        out.sort_by_key(|r| source_rank(&r.source));
        out
    }

    /// `uplinkState`: the halt, else "up" when any slot is up, else the best of connecting, replaced, stopped.
    pub fn uplink_state(&self) -> String {
        let b = self.lock();
        if !b.halted.is_empty() {
            return b.halted.clone();
        }
        let mut best = "stopped";
        for s in &b.slots {
            match s.uplink.as_str() {
                "up" => return "up".into(),
                "connecting" => best = "connecting",
                "replaced" if best == "stopped" => best = "replaced",
                _ => {}
            }
        }
        best.into()
    }

    /// `publishRelaysLocked`'s list: the slots while open, the gate halt's held relays, nothing for other halts.
    pub fn snapshot(&self, configured: &[String]) -> Vec<SnapshotRelay> {
        let b = self.lock();
        let mut out: Vec<SnapshotRelay> = Vec::new();
        if b.halted.is_empty() {
            out.extend(b.slots.iter().map(|s| SnapshotRelay {
                url: s.url.clone(),
                uplink: s.uplink.clone(),
                source: s.source.clone(),
            }));
        } else if lists_held_relays(&b.halted) {
            out.extend(b.slots.iter().map(|s| SnapshotRelay {
                url: s.url.clone(),
                uplink: b.halted.clone(),
                source: s.source.clone(),
            }));
            if b.slots.is_empty() {
                out.extend(configured.iter().map(|u| SnapshotRelay {
                    url: u.clone(),
                    uplink: b.halted.clone(),
                    source: String::new(),
                }));
            }
        }
        out.sort_by_key(|r| source_rank(&r.source));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Vec<String> {
        vec!["https://a.example".into(), "https://b.example".into()]
    }

    #[test]
    fn gate_hold_lists_the_configured_relays() {
        let b = RelayBoard::default();
        b.hold(halt::ANONYMOUS);
        assert_eq!(b.uplink_state(), "anonymous");
        let s = b.states(&cfg());
        assert_eq!(s.len(), 2);
        assert!(s.iter().all(|r| r.uplink == "anonymous" && r.rtt_ms == 0));
        assert_eq!(b.snapshot(&cfg()).len(), 2);
        // a closed gate with no relay is still "anonymous" (the halt comes before the slots)
        assert!(b.states(&[]).is_empty());
        assert_eq!(b.uplink_state(), "anonymous");
    }

    #[test]
    fn terminal_and_fail_closed_halts_stay() {
        let b = RelayBoard::default();
        b.hold(halt::ANONYMOUS);
        b.halt(halt::FAIL_CLOSED);
        b.halt(halt::ANONYMOUS);
        b.hold(halt::ANONYMOUS);
        assert_eq!(b.halted(), halt::FAIL_CLOSED);
        assert!(b.open(vec![]).is_none());
        assert!(b.snapshot(&cfg()).is_empty(), "fail-closed lists no relay");
        b.halt(halt::STOPPED);
        b.halt(halt::FAIL_CLOSED);
        assert_eq!(b.uplink_state(), "stopped");
    }

    #[test]
    fn open_slots_rank_and_best_state() {
        let b = RelayBoard::default();
        let g = b
            .open(vec![
                Slot {
                    url: "f".into(),
                    source: SOURCE_FALLBACK.into(),
                    uplink: "connecting".into(),
                    ..Slot::default()
                },
                Slot {
                    url: "c".into(),
                    uplink: "replaced".into(),
                    ..Slot::default()
                },
            ])
            .unwrap();
        assert_eq!(b.uplink_state(), "connecting");
        assert_eq!(b.states(&[])[0].url, "c");
        assert!(
            !b.set_uplink("c", g - 1, "up"),
            "a retired generation's report is ignored"
        );
        assert!(b.set_uplink("c", g, "up"));
        b.set_rtt("c", g, 0, 5);
        assert_eq!(b.uplink_state(), "up");
        assert_eq!(b.states(&[])[0].rtt_ms, 1);
        assert_eq!(RelayBoard::default().uplink_state(), "stopped");
    }

    #[test]
    fn an_up_pulse_is_latched_at_the_transition() {
        let b = RelayBoard::default();
        let g = b
            .open(vec![
                Slot {
                    url: "c".into(),
                    uplink: "connecting".into(),
                    ..Slot::default()
                },
                Slot {
                    url: "l".into(),
                    source: SOURCE_LEARNED.into(),
                    uplink: "connecting".into(),
                    ..Slot::default()
                },
            ])
            .unwrap();
        assert!(!b.set_uplink("l", g - 1, "up"), "a retired plan's report");
        assert!(!b.reached_up());
        assert!(b.last_up().is_none());
        // a learned slot of the current plan counts, as Go's slotConfigured reads the current slot list
        assert!(b.set_uplink("l", g, "up"));
        assert!(b.reached_up());
        assert!(b.set_uplink("l", g, "connecting"));
        assert!(b.set_uplink("c", g, "up"));
        let at_up = b.last_up().unwrap();
        assert!(b.set_uplink("c", g, "connecting"));
        // the pulse is gone from the slots but not from the latch; leaving up moves the last usable time
        assert_ne!(b.uplink_state(), "up");
        assert!(b.reached_up());
        assert!(b.last_up().unwrap() >= at_up);
        b.halt(halt::STOPPED);
        assert!(
            b.reached_up(),
            "a halt does not clear it (only a deletion hold does, P2-G)"
        );
    }
}
