//! Secret-fill refusals the phone sidecar answers before it types anything.
//!
//! The sidecar checks the fill target in both phases of a secret fill (and in a plain act fill):
//! a text fill on an unlocked screen needs a secure field, a keypad fill needs the keypad, and a
//! screen that changed since the observation is stale. Those answers travel as
//! [PhoneError::PolicyDenied] with their own code, so the agent sees which target to pick next
//! instead of a transport error that taints the session.

use crate::protocol::PhoneError;

/// The canonical code of a secure-target refusal, or None for any other code.
pub fn secure_fill_refusal_code(code: &str) -> Option<&'static str> {
    match code {
        "secure_target_required" => Some("secure_target_required"),
        "target_not_secure_field" => Some("target_not_secure_field"),
        "keypad_target_required" => Some("keypad_target_required"),
        "no_secure_target_detected" => Some("no_secure_target_detected"),
        _ => None,
    }
}

/// The receipt code of a [PhoneError::PolicyDenied] with this inner code.
pub(crate) fn policy_denied_code(code: &str) -> &'static str {
    match code {
        "launch_rejected" => "launch_rejected",
        other => secure_fill_refusal_code(other).unwrap_or("policy_denied"),
    }
}

/// Whether the sidecar refused a secret fill while checking it, before any keystroke: a
/// secure-target refusal, a stale observation or reference, or a secret bound elsewhere.
/// Every other error of a commit may have typed and stays unknown.
pub(crate) fn is_pre_send_fill_refusal(err: &PhoneError) -> bool {
    match err {
        PhoneError::PolicyDenied { code, .. } => secure_fill_refusal_code(code).is_some(),
        PhoneError::StaleSnapshot { .. } | PhoneError::SecretScopeMismatch { .. } => true,
        _ => false,
    }
}
