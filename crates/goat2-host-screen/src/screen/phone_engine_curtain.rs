//! Why the host privacy curtain is up, and what clears it (#6348).
//!
//! The input checks and `phone.observe()` read the same gate. The refusal and the observation
//! name its trigger, each with a fixed text, so an agent knows whether to wait, ask the person to
//! resume the phone, or retry after a protected step.

use goat2_phone::PrivacyCurtainGate;

use super::*;

/// What raised the host curtain on a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CurtainTrigger {
    /// GOAT's emergency stop (global curtain).
    EmergencyStop,
    /// A protected step such as a secret fill holds the curtain while it runs.
    ProtectedStep,
    /// The phone was paused in GOAT (a person took over, or paused it in Devices).
    Paused,
}

impl CurtainTrigger {
    /// The trigger of an active curtain on `device_id`, or `None` when it is clear.
    pub(super) fn of(curtain: &PrivacyCurtainGate, device_id: &str) -> Option<Self> {
        if curtain.is_global_curtain() {
            Some(Self::EmergencyStop)
        } else if curtain.active_hold_count(device_id) > 0 {
            Some(Self::ProtectedStep)
        } else if curtain.is_active(device_id) {
            Some(Self::Paused)
        } else {
            None
        }
    }

    /// The `privacyCurtainTrigger` value `phone.observe()` reports.
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::EmergencyStop => "emergency_stop",
            Self::ProtectedStep => "protected_step",
            Self::Paused => "paused",
        }
    }
}

pub(super) fn privacy_curtain_error(trigger: CurtainTrigger) -> PhoneError {
    let (message, next_step) = match trigger {
        CurtainTrigger::EmergencyStop => (
            "Privacy curtain is active because GOAT's emergency stop is on; phone operation was refused before sending.",
            "Stop. The person resumes phone control after the emergency stop; then call phone.observe() and claim control again.",
        ),
        CurtainTrigger::ProtectedStep => (
            "Privacy curtain is active while a protected step (such as a secret fill) runs on this phone; phone operation was refused before sending.",
            "Wait for the protected step to finish, then call phone.observe() and check privacyCurtainActive is false before retrying.",
        ),
        CurtainTrigger::Paused => (
            "Privacy curtain is active because this phone is paused in GOAT (a person took over or paused it); phone operation was refused before sending.",
            "Ask the person to resume the phone in Devices. phone.observe() reports privacyCurtainActive: true and privacyCurtainTrigger: \"paused\" until then.",
        ),
    };
    let token = SafeRefusalCode::parse_or_unknown("privacy_curtain_active");
    PhoneError::new("privacy_curtain_active", message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}
