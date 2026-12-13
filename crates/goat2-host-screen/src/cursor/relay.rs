//! From the host's cursor phases to the WebSocket: the `agent_cursor` frame's host rules (owner
//! 2026-11-29, PRD part3/cursor.md 3-5). Written new for GOAT 2; the v1 analogue is the desktop
//! preview's `cursor-state` events (`packages/contracts/src/desktopBrowser.ts:61-87` @ 916b5ccc1b2),
//! which v1 sent per event without a rate cap.
//!
//! - Latest only, per (thread, target): a newer snapshot replaces a held one.
//! - Coalesced: at most one frame per target per `min_gap` (one animation tick, about 30/s), so
//!   motion never floods the socket. A held snapshot goes out at its deadline; nothing runs at rest.
//! - A snapshot that hides the cursor (hidden or yielded: target or run ended, takeover, turned off)
//!   is still delivered, then the target is forgotten, so a reconnect never redraws a stale cursor.
//! - `current(thread)` is what a `subscribe_thread` gets after `thread_caught_up`: the latest
//!   snapshot of each live target of that thread.
//!
//! Time is passed in (`now`), so the rules are tested without a clock; the host's socket task sleeps
//! until `next_deadline()` and calls `flush_due`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use goat2_contracts::{AgentCursorPhase, AgentCursorSnapshot, ThreadId};

/// One animation tick at 30 frames per second.
pub const CURSOR_FRAME_GAP: Duration = Duration::from_millis(33);

/// A frame to send: the snapshot for connections subscribed to `thread_id`.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorFrame {
    pub thread_id: ThreadId,
    pub snapshot: AgentCursorSnapshot,
}

#[derive(Debug)]
struct Slot {
    last_sent: Option<Instant>,
    /// The newest snapshot not sent yet, with its earliest send time.
    held: Option<(AgentCursorSnapshot, Instant)>,
    /// The newest snapshot sent (for the replay after `thread_caught_up`).
    shown: Option<AgentCursorSnapshot>,
}

type SlotKey = (ThreadId, String);

/// The coalescing, latest-only relay between [`super::ScreenCursorPhases`] and the socket.
#[derive(Debug)]
pub struct CursorRelay {
    min_gap: Duration,
    slots: HashMap<SlotKey, Slot>,
}

fn gone(snapshot: &AgentCursorSnapshot) -> bool {
    matches!(
        snapshot.phase,
        AgentCursorPhase::Hidden | AgentCursorPhase::Yielded
    )
}

impl CursorRelay {
    pub fn new(min_gap: Duration) -> Self {
        Self {
            min_gap,
            slots: HashMap::new(),
        }
    }

    /// Take a snapshot for `thread_id` at `now`. Returns the frames to send now: usually none (held
    /// until the target's next tick, see [`Self::next_deadline`]) or one. A held snapshot that hides
    /// the cursor is never replaced by a later one: it goes out first, so a surface never misses an
    /// end even when the next owner reports inside the same tick.
    pub fn push(
        &mut self,
        thread_id: ThreadId,
        snapshot: AgentCursorSnapshot,
        now: Instant,
    ) -> Vec<CursorFrame> {
        let key = (thread_id.clone(), snapshot.identity.target_id.clone());
        let mut frames = Vec::new();
        let slot = self.slots.entry(key.clone()).or_insert(Slot {
            last_sent: None,
            held: None,
            shown: None,
        });
        if slot.held.as_ref().is_some_and(|(held, _)| gone(held))
            && let Some((held, _)) = slot.held.take()
        {
            frames.push(self.send(&key, held, now));
        }
        let slot = self.slots.get_mut(&key).expect("slot was just made");
        let due = slot.last_sent.map_or(now, |sent| sent + self.min_gap);
        if due <= now {
            // An overdue held snapshot that shows the cursor is superseded by this newer one.
            slot.held = None;
            frames.push(self.send(&key, snapshot, now));
        } else {
            slot.held = Some((snapshot, due));
        }
        frames
    }

    /// Record a sent snapshot. A hiding one clears the replay (`shown`) but keeps the pacing
    /// (`last_sent`), so the next owner's first frame still waits for the tick.
    fn send(&mut self, key: &SlotKey, snapshot: AgentCursorSnapshot, now: Instant) -> CursorFrame {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.last_sent = Some(now);
            slot.shown = (!gone(&snapshot)).then(|| snapshot.clone());
        }
        CursorFrame {
            thread_id: key.0.clone(),
            snapshot,
        }
    }

    /// When the flusher must wake next: a held snapshot falls due, or an ended target's slot
    /// expires (its tick after the final frame) and can be dropped. `None` when neither: sleep,
    /// no timer.
    pub fn next_deadline(&self) -> Option<Instant> {
        let gap = self.min_gap;
        self.slots
            .values()
            .filter_map(|s| match (&s.held, &s.shown, s.last_sent) {
                (Some((_, due)), _, _) => Some(*due),
                (None, None, Some(sent)) => Some(sent + gap),
                _ => None,
            })
            .min()
    }

    /// Send every held snapshot that is due at `now`, and drop slots of ended targets once their
    /// tick has passed (memory stays bounded by the targets that are live or just ended).
    pub fn flush_due(&mut self, now: Instant) -> Vec<CursorFrame> {
        let due: Vec<SlotKey> = self
            .slots
            .iter()
            .filter(|(_, s)| s.held.as_ref().is_some_and(|(_, at)| *at <= now))
            .map(|(k, _)| k.clone())
            .collect();
        let mut frames = Vec::new();
        for key in due {
            let Some((snapshot, _)) = self.slots.get_mut(&key).and_then(|s| s.held.take()) else {
                continue;
            };
            frames.push(self.send(&key, snapshot, now));
        }
        let gap = self.min_gap;
        self.slots.retain(|_, s| {
            s.shown.is_some()
                || s.held.is_some()
                || s.last_sent.is_some_and(|sent| sent + gap > now)
        });
        frames
    }

    /// The latest sent snapshot of each live target of `thread_id`: the replay after
    /// `thread_caught_up`. A held newer snapshot is not included; it follows as a frame.
    pub fn current(&self, thread_id: &ThreadId) -> Vec<AgentCursorSnapshot> {
        let mut out: Vec<_> = self
            .slots
            .iter()
            .filter(|((t, _), _)| t == thread_id)
            .filter_map(|(_, s)| s.shown.clone())
            .collect();
        out.sort_by(|a, b| a.identity.target_id.cmp(&b.identity.target_id));
        out
    }
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{AgentCursorOwner, AgentCursorPoint, RunId};

    use super::*;

    fn snap_of(
        run: &str,
        target: &str,
        sequence: u64,
        phase: AgentCursorPhase,
        fx: f64,
    ) -> AgentCursorSnapshot {
        AgentCursorSnapshot {
            identity: AgentCursorOwner {
                environment_id: "env".into(),
                run_id: RunId::new(run),
                turn_id: "turn".into(),
                target_id: target.into(),
                generation: 1,
                sequence,
            },
            phase,
            point: Some(AgentCursorPoint { fx, fy: 0.5 }),
            label: None,
            needs_you: None,
            action: None,
            target_bounds: None,
            swipe_trail: None,
        }
    }

    fn snap(target: &str, sequence: u64, phase: AgentCursorPhase, fx: f64) -> AgentCursorSnapshot {
        snap_of("run", target, sequence, phase, fx)
    }

    fn thread() -> ThreadId {
        ThreadId::new("thread-1")
    }

    /// packages/agent-cursor ordering.ts acceptsCursorState (= v1 CursorStateOrdering.ts:16-39).
    fn surface_accepts(previous: Option<&AgentCursorSnapshot>, next: &AgentCursorSnapshot) -> bool {
        let Some(previous) = previous else {
            return true;
        };
        let (a, b) = (&previous.identity, &next.identity);
        let same = a.environment_id == b.environment_id
            && a.run_id == b.run_id
            && a.turn_id == b.turn_id
            && a.target_id == b.target_id
            && a.generation == b.generation;
        if same {
            b.sequence > a.sequence && (!gone(previous) || gone(next))
        } else {
            gone(previous) || b.generation > a.generation
        }
    }

    /// What a surface holds after receiving these frames in order (it drops what it refuses).
    fn surface_after(frames: &[CursorFrame]) -> Option<AgentCursorSnapshot> {
        let mut held: Option<AgentCursorSnapshot> = None;
        for frame in frames {
            if surface_accepts(held.as_ref(), &frame.snapshot) {
                held = Some(frame.snapshot.clone());
            }
        }
        held
    }

    #[test]
    fn a_burst_of_moves_sends_at_most_one_frame_per_tick_and_the_latest_wins() {
        let mut relay = CursorRelay::new(CURSOR_FRAME_GAP);
        let t0 = Instant::now();
        let first = relay.push(thread(), snap("tab", 1, AgentCursorPhase::Moving, 0.1), t0);
        assert_eq!(
            first
                .iter()
                .map(|f| f.snapshot.identity.sequence)
                .collect::<Vec<_>>(),
            [1]
        );
        for (i, ms) in (2..=11).zip(1u64..) {
            let at = t0 + Duration::from_millis(ms * 2);
            assert!(
                relay
                    .push(
                        thread(),
                        snap("tab", i, AgentCursorPhase::Moving, 0.1 * i as f64),
                        at
                    )
                    .is_empty()
            );
        }
        assert_eq!(relay.next_deadline(), Some(t0 + CURSOR_FRAME_GAP));
        assert!(relay.flush_due(t0 + Duration::from_millis(32)).is_empty());
        let sent = relay.flush_due(t0 + CURSOR_FRAME_GAP);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].snapshot.identity.sequence, 11);
        assert_eq!(
            relay.next_deadline(),
            None,
            "nothing held: no timer at rest"
        );
    }

    #[test]
    fn targets_are_paced_independently() {
        let mut relay = CursorRelay::new(CURSOR_FRAME_GAP);
        let t0 = Instant::now();
        assert_eq!(
            relay
                .push(thread(), snap("a", 1, AgentCursorPhase::Moving, 0.1), t0)
                .len(),
            1
        );
        assert_eq!(
            relay
                .push(thread(), snap("b", 1, AgentCursorPhase::Moving, 0.1), t0)
                .len(),
            1
        );
    }

    #[test]
    fn a_hiding_snapshot_is_delivered_and_a_reconnect_draws_nothing_stale() {
        let mut relay = CursorRelay::new(CURSOR_FRAME_GAP);
        let t0 = Instant::now();
        relay.push(thread(), snap("tab", 1, AgentCursorPhase::Moving, 0.2), t0);
        relay.push(
            thread(),
            snap("other", 1, AgentCursorPhase::Resting, 0.3),
            t0,
        );
        assert_eq!(relay.current(&thread()).len(), 2);
        assert!(
            relay
                .push(
                    thread(),
                    snap("tab", 2, AgentCursorPhase::Hidden, 0.2),
                    t0 + Duration::from_millis(5)
                )
                .is_empty()
        );
        let sent = relay.flush_due(t0 + CURSOR_FRAME_GAP);
        assert_eq!(sent[0].snapshot.phase, AgentCursorPhase::Hidden);
        let replay = relay.current(&thread());
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].identity.target_id, "other");
    }

    #[test]
    fn an_end_held_inside_the_tick_is_never_replaced_by_the_next_owner() {
        // Run A shows, ends inside the tick, run B starts on the same target before the deadline.
        let mut relay = CursorRelay::new(CURSOR_FRAME_GAP);
        let t0 = Instant::now();
        let mut frames = relay.push(
            thread(),
            snap_of("a", "tab", 1, AgentCursorPhase::Moving, 0.2),
            t0,
        );
        frames.extend(relay.push(
            thread(),
            snap_of("a", "tab", 2, AgentCursorPhase::Hidden, 0.2),
            t0 + Duration::from_millis(5),
        ));
        frames.extend(relay.push(
            thread(),
            snap_of("b", "tab", 1, AgentCursorPhase::Thinking, 0.4),
            t0 + Duration::from_millis(10),
        ));
        frames.extend(relay.flush_due(t0 + Duration::from_millis(10) + CURSOR_FRAME_GAP));
        let phases: Vec<_> = frames
            .iter()
            .map(|f| {
                (
                    f.snapshot.identity.run_id.0.clone(),
                    f.snapshot.phase.clone(),
                )
            })
            .collect();
        assert_eq!(
            phases,
            [
                ("a".into(), AgentCursorPhase::Moving),
                ("a".into(), AgentCursorPhase::Hidden),
                ("b".into(), AgentCursorPhase::Thinking),
            ]
        );
        let held = surface_after(&frames).unwrap();
        assert_eq!(
            (held.identity.run_id.0.as_str(), held.phase),
            ("b", AgentCursorPhase::Thinking)
        );
        // The pacing survived the end: B's first frame waited for the tick after the hide.
        assert!(frames[2].snapshot.identity.run_id.0 == "b");
    }

    #[test]
    fn an_overdue_held_end_still_goes_out_before_a_later_report() {
        // The deadline passed but the flusher has not run yet when the next owner reports.
        let mut relay = CursorRelay::new(CURSOR_FRAME_GAP);
        let t0 = Instant::now();
        let mut frames = relay.push(
            thread(),
            snap_of("a", "tab", 1, AgentCursorPhase::Moving, 0.2),
            t0,
        );
        frames.extend(relay.push(
            thread(),
            snap_of("a", "tab", 2, AgentCursorPhase::Hidden, 0.2),
            t0 + Duration::from_millis(5),
        ));
        frames.extend(relay.push(
            thread(),
            snap_of("b", "tab", 1, AgentCursorPhase::Thinking, 0.4),
            t0 + Duration::from_millis(60),
        ));
        frames.extend(relay.flush_due(t0 + Duration::from_millis(200)));
        assert!(
            frames
                .iter()
                .any(|f| f.snapshot.phase == AgentCursorPhase::Hidden)
        );
        assert_eq!(surface_after(&frames).unwrap().identity.run_id.0, "b");
    }

    #[test]
    fn an_ended_slot_asks_the_flusher_to_wake_once_and_is_then_dropped() {
        let mut relay = CursorRelay::new(CURSOR_FRAME_GAP);
        let t0 = Instant::now();
        relay.push(thread(), snap("tab", 1, AgentCursorPhase::Moving, 0.2), t0);
        let end = relay.push(
            thread(),
            snap("tab", 2, AgentCursorPhase::Hidden, 0.2),
            t0 + CURSOR_FRAME_GAP,
        );
        assert_eq!(end.len(), 1, "the end goes out now");
        // Nothing is held, yet the flusher must wake once to drop the ended slot.
        assert_eq!(relay.next_deadline(), Some(t0 + CURSOR_FRAME_GAP * 2));
        assert!(relay.flush_due(t0 + CURSOR_FRAME_GAP * 2).is_empty());
        assert!(relay.slots.is_empty());
        assert_eq!(relay.next_deadline(), None, "then no timer at rest");
    }

    #[test]
    fn ended_slots_are_dropped_after_their_tick() {
        let mut relay = CursorRelay::new(CURSOR_FRAME_GAP);
        let t0 = Instant::now();
        relay.push(thread(), snap("tab", 1, AgentCursorPhase::Moving, 0.2), t0);
        relay.push(
            thread(),
            snap("tab", 2, AgentCursorPhase::Hidden, 0.2),
            t0 + CURSOR_FRAME_GAP,
        );
        relay.flush_due(t0 + CURSOR_FRAME_GAP * 3);
        assert!(relay.slots.is_empty());
    }

    #[test]
    fn the_replay_is_per_thread_and_holds_back_unsent_snapshots() {
        let mut relay = CursorRelay::new(CURSOR_FRAME_GAP);
        let t0 = Instant::now();
        relay.push(thread(), snap("tab", 1, AgentCursorPhase::Moving, 0.2), t0);
        relay.push(
            ThreadId::new("thread-2"),
            snap("tab", 1, AgentCursorPhase::Acting, 0.9),
            t0,
        );
        relay.push(
            thread(),
            snap("tab", 2, AgentCursorPhase::Moving, 0.4),
            t0 + Duration::from_millis(1),
        );
        let replay = relay.current(&thread());
        assert_eq!(replay.len(), 1);
        assert_eq!(
            replay[0].identity.sequence, 1,
            "the held newer snapshot follows as a frame"
        );
    }
}
