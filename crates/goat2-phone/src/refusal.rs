//! Secret-fill target refusals of the phone sidecar.
//!
//! The sidecar checks a fill's target before it types: a text fill on an unlocked screen needs a
//! secure field, a keypad fill needs the keypad. Those answers travel as
//! [crate::PhoneError::PolicyDenied] with their own code, so the agent sees which target to pick
//! next. On prepare_fill_secret (no secret sent yet) and on an act fill they are refusals with
//! nothing sent; on commit_fill_secret, which carries the secret, they keep their code but the
//! effect stays unknown and the session tainted.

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
