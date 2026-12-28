//! Holds a command to the pauses that had happened when it was given.

use super::*;
use crate::protocol::PhoneError;

/// The pause epoch of a device when a command was given. The epoch grows with every pause and stop and never shrinks, so a
/// command that was given before a pause stays stale after the resume. A flag would read "not paused" again, and a control
/// epoch says nothing about a command that names none.
#[derive(Debug, Clone)]
pub struct PauseFence {
    gate: Arc<PrivacyCurtainGate>,
    device_id: String,
    given_at: u64,
}

impl PauseFence {
    pub(crate) fn now(gate: &Arc<PrivacyCurtainGate>, device_id: &str) -> Self {
        Self {
            gate: Arc::clone(gate),
            device_id: device_id.to_owned(),
            given_at: gate.pause_epoch(device_id),
        }
    }

    /// Fails when the device was paused or stopped since, whether or not it was resumed.
    pub(crate) fn check(&self) -> Result<(), PhoneError> {
        let current = self.gate.pause_epoch(&self.device_id);
        if current == self.given_at {
            return Ok(());
        }
        Err(PhoneError::StalePauseEpoch {
            given_at: self.given_at,
            current,
        })
    }
}

impl PartialEq for PauseFence {
    fn eq(&self, other: &Self) -> bool {
        self.given_at == other.given_at
            && self.device_id == other.device_id
            && Arc::ptr_eq(&self.gate, &other.gate)
    }
}

impl Eq for PauseFence {}
