//! Monotonic turn-ID barge-in cancellation state machine.
//!
//! Guarantees that once the user barges in (via explicit button, WS control frame,
//! or `EnergyVad` `SpeechStart` while the assistant is speaking/thinking), the
//! active turn ID advances monotonically, all in-flight producers watching the
//! turn channel cancel immediately, and any delayed audio/text output tagged with
//! `turn_id < active_turn_id` is dropped deterministically.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::LiveVoiceSessionState;
use tokio::sync::watch;

use crate::speech::VadEventKind;

/// Outcome of a barge-in cancellation request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BargeInTransition {
    pub accepted: bool,
    pub cancelled_turn_id: u64,
    pub active_turn_id: u64,
    pub state: LiveVoiceSessionState,
    pub reason: String,
}

/// Thread-safe monotonic turn gate shared across HTTP handlers, WS audio/control
/// loops, and streaming assistant output forwarders.
pub struct MonotonicTurnGate {
    active_turn_id: AtomicU64,
    inner: Mutex<GateInner>,
    /// Always replaced, never sent: a plain send keeps the old value while nobody listens.
    turn_tx: watch::Sender<u64>,
}

struct GateInner {
    state: LiveVoiceSessionState,
}

impl Default for MonotonicTurnGate {
    fn default() -> Self {
        Self::new(LiveVoiceSessionState::Connecting)
    }
}

impl MonotonicTurnGate {
    #[must_use]
    pub fn new(initial_state: LiveVoiceSessionState) -> Self {
        let (turn_tx, _rx) = watch::channel(1u64);
        Self {
            active_turn_id: AtomicU64::new(1),
            inner: Mutex::new(GateInner {
                state: initial_state,
            }),
            turn_tx,
        }
    }

    #[must_use]
    pub fn active_turn_id(&self) -> u64 {
        self.active_turn_id.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn state(&self) -> LiveVoiceSessionState {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).state
    }

    /// Subscribes to monotonic turn-ID changes so in-flight TTS/LLM tasks abort
    /// immediately when `*rx.borrow() > my_turn_id`.
    #[must_use]
    pub fn subscribe_turn(&self) -> watch::Receiver<u64> {
        self.turn_tx.subscribe()
    }

    /// Advances to the next turn when starting a fresh user/assistant turn.
    pub fn begin_next_turn(&self, next_state: LiveVoiceSessionState) -> u64 {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let next = self
            .active_turn_id
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
        inner.state = next_state;
        self.turn_tx.send_replace(next);
        next
    }

    /// Updates the session state only if `turn_id` is still the current turn.
    pub fn set_state_for_turn(&self, turn_id: u64, next_state: LiveVoiceSessionState) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let current = self.active_turn_id.load(Ordering::SeqCst);
        if turn_id < current {
            return false;
        }
        inner.state = next_state;
        true
    }

    /// Triggers monotonic barge-in cancellation.
    ///
    /// If `expected_turn_id` is supplied and is strictly older than `active_turn_id`,
    /// the request is idempotently ignored (`accepted = false`) so duplicate late
    /// barge-in calls cannot double-cancel a newer turn.
    pub fn trigger_barge_in(
        &self,
        expected_turn_id: Option<u64>,
        reason: impl Into<String>,
    ) -> BargeInTransition {
        let reason = reason.into();
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let current = self.active_turn_id.load(Ordering::SeqCst);
        if let Some(expected) = expected_turn_id
            && expected < current
        {
            return BargeInTransition {
                accepted: false,
                cancelled_turn_id: expected,
                active_turn_id: current,
                state: inner.state,
                reason,
            };
        }
        let next = current.saturating_add(1);
        self.active_turn_id.store(next, Ordering::SeqCst);
        inner.state = LiveVoiceSessionState::Interrupted;
        self.turn_tx.send_replace(next);
        BargeInTransition {
            accepted: true,
            cancelled_turn_id: current,
            active_turn_id: next,
            state: LiveVoiceSessionState::Interrupted,
            reason,
        }
    }

    /// Returns `true` only when `turn_id` is not superseded by a newer turn.
    #[must_use]
    pub fn should_accept_output(&self, turn_id: u64) -> bool {
        turn_id >= self.active_turn_id.load(Ordering::SeqCst)
    }

    /// Evaluates a host `EnergyVad` event for automatic voice barge-in.
    ///
    /// Only triggers when the assistant is currently `Speaking` or `Thinking`
    /// and VAD detects `SpeechStart`.
    pub fn evaluate_vad_barge_in(&self, event: VadEventKind) -> Option<BargeInTransition> {
        if event != VadEventKind::SpeechStart {
            return None;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !matches!(
            inner.state,
            LiveVoiceSessionState::Speaking | LiveVoiceSessionState::Thinking
        ) {
            return None;
        }
        let current = self.active_turn_id.load(Ordering::SeqCst);
        let next = current.saturating_add(1);
        self.active_turn_id.store(next, Ordering::SeqCst);
        inner.state = LiveVoiceSessionState::Interrupted;
        self.turn_tx.send_replace(next);
        Some(BargeInTransition {
            accepted: true,
            cancelled_turn_id: current,
            active_turn_id: next,
            state: LiveVoiceSessionState::Interrupted,
            reason: "vad_speech_start".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn barge_in_advances_turn_id_monotonically_and_drops_stale_output() {
        let gate = MonotonicTurnGate::new(LiveVoiceSessionState::Speaking);
        assert_eq!(gate.active_turn_id(), 1);
        assert!(gate.should_accept_output(1));

        let rx = gate.subscribe_turn();
        let first = gate.trigger_barge_in(Some(1), "user_interrupt");
        assert!(first.accepted);
        assert_eq!(first.cancelled_turn_id, 1);
        assert_eq!(first.active_turn_id, 2);
        assert_eq!(first.state, LiveVoiceSessionState::Interrupted);
        assert_eq!(*rx.borrow(), 2);

        // Delayed audio/text packets from cancelled turn 1 MUST be dropped.
        assert!(!gate.should_accept_output(1));
        assert!(!gate.set_state_for_turn(1, LiveVoiceSessionState::Speaking));
        assert!(gate.should_accept_output(2));

        // Duplicate late barge-in targeting already-cancelled turn 1 must be ignored.
        let stale = gate.trigger_barge_in(Some(1), "late_duplicate");
        assert!(!stale.accepted);
        assert_eq!(stale.active_turn_id, 2);
    }

    #[test]
    fn a_late_subscriber_sees_the_turn_that_is_current() {
        let gate = MonotonicTurnGate::new(LiveVoiceSessionState::Speaking);
        // Nobody listens while the turn moves on, in each of the three ways it can.
        assert_eq!(gate.begin_next_turn(LiveVoiceSessionState::Speaking), 2);
        assert_eq!(*gate.subscribe_turn().borrow(), 2);
        assert!(gate.trigger_barge_in(None, "user_interrupt").accepted);
        assert_eq!(*gate.subscribe_turn().borrow(), 3);
        assert!(gate.set_state_for_turn(3, LiveVoiceSessionState::Speaking));
        assert!(
            gate.evaluate_vad_barge_in(VadEventKind::SpeechStart)
                .is_some()
        );
        assert_eq!(*gate.subscribe_turn().borrow(), 4);
    }

    #[test]
    fn vad_speech_start_only_barges_in_while_speaking_or_thinking() {
        let gate = MonotonicTurnGate::new(LiveVoiceSessionState::Listening);
        assert!(
            gate.evaluate_vad_barge_in(VadEventKind::SpeechStart)
                .is_none()
        );
        assert_eq!(gate.active_turn_id(), 1);

        assert!(gate.set_state_for_turn(1, LiveVoiceSessionState::Speaking));
        let transition = gate
            .evaluate_vad_barge_in(VadEventKind::SpeechStart)
            .expect("vad should barge in while speaking");
        assert!(transition.accepted);
        assert_eq!(transition.cancelled_turn_id, 1);
        assert_eq!(transition.active_turn_id, 2);
        assert_eq!(transition.reason, "vad_speech_start");
        assert!(!gate.should_accept_output(1));

        // End-of-speech never triggers barge-in.
        assert!(
            gate.evaluate_vad_barge_in(VadEventKind::EndOfSpeech)
                .is_none()
        );
    }
}
