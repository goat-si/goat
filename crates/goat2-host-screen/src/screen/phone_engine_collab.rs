//! Person/agent co-driving on a phone: agent mutations yield while a person uses the device
//! (see [crate::screen::collab]).

use crate::screen::collab::{CollabGate, HumanInputKind, SurfaceCollabState};

use super::{Goat2PhoneEngine, PhoneError};

const HUMAN_ACTIVE_NEXT_STEP: &str = "A person is using this phone. Nothing was sent; wait retryAfterMs, call phone.observe(), then continue.";
const OBSERVE_AFTER_HUMAN_NEXT_STEP: &str = "A person used this phone since your last observation. Nothing was sent; call phone.observe() and act on the fresh snapshot.";

/// Device ids arrive from the live preview and from bindings in different letter cases (iOS UDIDs).
pub(super) fn collab_key(device_id: &str) -> String {
    device_id.trim().to_ascii_uppercase()
}

impl Goat2PhoneEngine {
    /// Refuses an agent mutation, nothing sent, while a person is using `device_id` or before the
    /// agent has observed it again after the person finished.
    pub(in crate::screen) fn require_collab(&self, device_id: &str) -> Result<(), PhoneError> {
        match self.collab.gate(&collab_key(device_id)) {
            CollabGate::Continue => Ok(()),
            CollabGate::Yield { retry_after_ms } => Err(PhoneError::not_sent(
                "human_input_active",
                HUMAN_ACTIVE_NEXT_STEP,
            )
            .with_retry_after_ms(retry_after_ms)),
            CollabGate::NeedsObserve => Err(PhoneError::not_sent(
                "stale_reference",
                OBSERVE_AFTER_HUMAN_NEXT_STEP,
            )),
        }
    }

    /// Whether a person is using the phone right now.
    pub(super) fn is_person_active(&self, device_id: &str) -> bool {
        matches!(
            self.collab.gate(&collab_key(device_id)),
            CollabGate::Yield { .. }
        )
    }

    pub(super) fn collab_observed(&self, device_id: &str) {
        self.collab.mark_observed(&collab_key(device_id));
    }

    /// The phone's co-driving state as `phone.describe()` reports it: emergency stop, then a
    /// pause, then an access denial, then a person's live input.
    pub(super) fn collab_state_with_paused(
        &self,
        device_id: &str,
        access_denied: bool,
        device_paused: bool,
    ) -> SurfaceCollabState {
        let mut states = vec![self.collab.state(&collab_key(device_id))];
        if self.is_emergency_stopped() {
            states.push(SurfaceCollabState::HardStop);
        } else if device_paused || self.is_device_stopped(device_id) {
            states.push(SurfaceCollabState::SoftPause);
        }
        if access_denied {
            states.push(SurfaceCollabState::Blocked);
        }
        SurfaceCollabState::strongest(states)
    }

    #[cfg(test)]
    pub(in crate::screen) fn advance_collab_clock_for_test(&self, ms: u64) {
        self.collab.advance_for_test(ms);
    }

    pub(super) fn collab_note_human_input(&self, device_id: &str, kind: HumanInputKind) -> bool {
        self.collab.note_human_input(&collab_key(device_id), kind)
    }
}
