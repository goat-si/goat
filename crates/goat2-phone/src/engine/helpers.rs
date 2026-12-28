//! Receipt and observation safety helpers.

use super::*;

pub(super) fn refused(
    snapshot_id: Option<SnapshotId>,
    code: &str,
    detail: Value,
) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id,
        error_code: Some(code.to_owned()),
        nothing_sent: true,
        detail,
    }
}

/// The receipt of a call that an error stopped before anything was sent.
pub(super) fn refused_by(
    snapshot_id: Option<SnapshotId>,
    method: &str,
    err: &PhoneError,
) -> CommandReceipt {
    let detail = crate::refusal::error_detail(method, err);
    refused(snapshot_id, error_code_for(err), detail)
}

/// The receipt when the screen could not be read before an input. A missing phone or one that took too long is named: waiting
/// for an app to come up would not help there.
pub(super) fn screen_unknown(
    snapshot_id: Option<SnapshotId>,
    method: &str,
    err: &PhoneError,
) -> CommandReceipt {
    match err {
        PhoneError::Disconnected { .. } => refused_by(snapshot_id, method, err),
        PhoneError::PolicyDenied { code, .. } if code == "ax_timeout" => {
            refused_by(snapshot_id, method, err)
        }
        _ => refused(
            snapshot_id,
            "foreground_app_unknown",
            json!({ "method": method, "code": "foreground_app_unknown" }),
        ),
    }
}

pub(super) fn unverifiable(
    snapshot_id: Option<SnapshotId>,
    code: &str,
    method: &str,
) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Unverifiable,
        effect: ActionEffect::Unknown,
        snapshot_id,
        error_code: Some(code.to_owned()),
        nothing_sent: false,
        detail: json!({ "method": method, "tainted": true }),
    }
}

pub(super) fn resolve_element<'a>(
    last_obs: Option<&'a Observation>,
    ref_id: &str,
    snapshot_id: Option<&SnapshotId>,
) -> Result<(ElementRef, &'a ObservedElement), &'static str> {
    let obs = last_obs.ok_or("no_active_snapshot")?;
    if let Some(expected) = snapshot_id
        && expected != &obs.snapshot_id
    {
        return Err("stale_snapshot");
    }
    let el = obs
        .elements
        .iter()
        .find(|e| e.element_ref.ref_id == ref_id)
        .ok_or("element_not_found")?;
    Ok((el.element_ref.clone(), el))
}

pub(super) fn has_secure_field(obs: &Observation) -> bool {
    obs.elements.iter().any(|e| e.is_secure)
}

/// Foreground apps that render web pages: a host secret typed there could reach any site, past the
/// blocked-host checks the tab path applies to a trusted URL, so host-held fills refuse them.
const BROWSER_BUNDLES: &[&str] = &[
    "com.apple.mobilesafari",
    "com.apple.safariviewservice",
    "com.google.chrome.ios",
    "org.mozilla.ios.firefox",
    "org.mozilla.ios.focus",
    "com.microsoft.msedge",
    "com.brave.ios.browser",
    "com.duckduckgo.mobile.ios",
    "com.opera.operatouch",
    "com.android.chrome",
    "com.chrome.beta",
    "com.chrome.dev",
    "com.chrome.canary",
    "org.mozilla.firefox",
    "org.mozilla.firefox_beta",
    "org.mozilla.focus",
    "com.microsoft.emmx",
    "com.brave.browser",
    "com.duckduckgo.mobile.android",
    "com.opera.browser",
    "com.opera.mini.native",
    "com.sec.android.app.sbrowser",
    "com.vivaldi.browser",
    "com.kiwibrowser.browser",
    "com.google.android.googlequicksearchbox",
];

fn is_browser_bundle(bundle: &str) -> bool {
    let bundle = bundle.to_ascii_lowercase();
    BROWSER_BUNDLES.contains(&bundle.as_str())
}

/// Where a secret fill may go. Device-held aliases: a secure field or the lock-screen keypad.
/// Host-held refs: only an explicitly unlocked device, a secure field, and a known non-browser app.
pub(super) fn fill_target_check(obs: &Observation, host_held: bool) -> Result<(), &'static str> {
    if !host_held {
        if obs.locked != Some(true) && !has_secure_field(obs) {
            return Err("no_secure_target_detected");
        }
        return Ok(());
    }
    if obs.locked != Some(false) {
        return Err("device_locked");
    }
    if !has_secure_field(obs) {
        return Err("no_secure_target_detected");
    }
    match obs.foreground_bundle.as_deref() {
        Some(bundle) if !bundle.trim().is_empty() && !is_browser_bundle(bundle) => Ok(()),
        _ => Err("secret_destination_refused"),
    }
}

pub(super) fn point_hits_secure_element(obs: &Observation, x: f64, y: f64) -> bool {
    obs.elements.iter().any(|e| {
        e.is_secure
            && e.bounds.width > 0.0
            && e.bounds.height > 0.0
            && x >= e.bounds.x
            && x <= e.bounds.x + e.bounds.width
            && y >= e.bounds.y
            && y <= e.bounds.y + e.bounds.height
    })
}

pub(super) fn error_code_for(err: &PhoneError) -> &'static str {
    match err {
        PhoneError::Unimplemented(_) => "unimplemented",
        PhoneError::StaleSnapshot { .. } => "stale_snapshot",
        PhoneError::PolicyDenied { code, .. } => crate::refusal::policy_denied_code(code),
        PhoneError::Busy { code, .. } => {
            crate::refusal::transient_busy_code(code).unwrap_or("device_busy")
        }
        PhoneError::TaintedSession { .. } => "tainted_session",
        PhoneError::ControlLocked(_) => "control_locked",
        PhoneError::StaleControlEpoch { .. } | PhoneError::StalePauseEpoch { .. } => {
            "stale_control_epoch"
        }
        PhoneError::Disconnected { cause } => cause.error_code(),
        PhoneError::SecretScopeMismatch { .. } => "secret_scope_mismatch",
        PhoneError::SecretNotFound(_) => "secret_not_found",
        PhoneError::SecretUnavailable(_) => "secret_unavailable",
        PhoneError::DeviceNotFound(_) => "device_not_found",
        PhoneError::InvalidArgument(_) => "invalid_argument",
        PhoneError::Transport(_) => "transport_error",
    }
}
