//! Explain `surface_metadata_invalid` without admitting the frame. Fixed messages never expose app
//! names or screen text.

use serde_json::Value;

use super::surface_leak::{conflicting_attestation, known_surface_field, malformed_surface_field};

/// Set by the host when the app in front differs from the one a refresh just reported.
pub(crate) const FOREGROUND_MISMATCH_KEY: &str = "foregroundRefreshMismatch";

/// The cause when the frame also carries a security finding. It comes before every other cause.
pub(crate) const SECURITY_FINDING: &str = "security_finding_reported";

const SYSTEM_SHELL: &str = "com.apple.springboard";

/// The cause of an unattested or malformed frame: a stable token and one sentence for people.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceCause {
    pub token: &'static str,
    pub reason: &'static str,
}

const CAUSES: &[SurfaceCause] = &[
    SurfaceCause {
        token: SECURITY_FINDING,
        reason: "the unchecked screen also reported a lock, a password field, a privacy curtain or a protected surface",
    },
    SurfaceCause {
        token: "surface_field_malformed",
        reason: "a field of the surface report had the wrong type",
    },
    SurfaceCause {
        token: "surface_attestation_conflict",
        reason: "the driver reported the surface as both checked and unchecked",
    },
    SurfaceCause {
        token: "foreground_bundle_missing",
        reason: "the driver did not say which app is in front",
    },
    SurfaceCause {
        token: "foreground_bundle_mismatch",
        reason: "the frame shows another app than the one now in front",
    },
    SurfaceCause {
        token: "system_layer_unread",
        reason: "the system layer above the app could not be read completely; a system dialog may be open or just closed",
    },
    SurfaceCause {
        token: "accessibility_tree_timeout",
        reason: "the app did not list its screen elements in time",
    },
    SurfaceCause {
        token: "accessibility_tree_truncated",
        reason: "the list of screen elements was cut short",
    },
    SurfaceCause {
        token: "window_transition",
        reason: "a window was still opening or closing",
    },
    SurfaceCause {
        token: "lock_state_unknown",
        reason: "the driver could not tell whether the phone is locked",
    },
    SurfaceCause {
        token: "attestation_missing",
        reason: "the driver could not check the surface and gave no reason",
    },
];

const WINDOW_GAPS: &[SurfaceCause] = &[
    SurfaceCause {
        token: "window_position_unproven",
        reason: "the simulator could not verify the app window position",
    },
    SurfaceCause {
        token: "window_size_unknown",
        reason: "the simulator could not determine the app window size",
    },
    SurfaceCause {
        token: "other_apps_unproven",
        reason: "the simulator could not check all other visible apps",
    },
];

pub(crate) fn window_gap(detail: &Value) -> Option<SurfaceCause> {
    let gaps = detail.get("surfaceGaps")?.as_array()?;
    WINDOW_GAPS
        .iter()
        .copied()
        .find(|cause| gaps.iter().any(|gap| gap == cause.token))
}

pub fn surface_cause(token: &str) -> Option<SurfaceCause> {
    CAUSES
        .iter()
        .chain(WINDOW_GAPS)
        .copied()
        .find(|cause| cause.token == token)
}

pub fn surface_field(name: &str) -> Option<&'static str> {
    known_surface_field(name)
}

/// The name of the surface field with the wrong type, when that is the cause.
pub(crate) fn malformed_field(detail: &Value) -> Option<&'static str> {
    malformed_surface_field(detail.as_object()?)
}

/// The most specific cause `detail` gives for not being attested.
pub(crate) fn cause_of(detail: &Value) -> SurfaceCause {
    named(cause_token(detail))
}

/// The cause of a frame that also carries a security finding.
pub(crate) fn security_finding_cause() -> SurfaceCause {
    named(SECURITY_FINDING)
}

fn named(token: &str) -> SurfaceCause {
    surface_cause(token).unwrap_or(SurfaceCause {
        token: "attestation_missing",
        reason: "the driver could not check the surface and gave no reason",
    })
}

fn cause_token(detail: &Value) -> &'static str {
    let Some(obj) = detail.as_object() else {
        return "attestation_missing";
    };
    let is_true = |key: &str| obj.get(key) == Some(&Value::Bool(true));
    if malformed_surface_field(obj).is_some() {
        return "surface_field_malformed";
    }
    if conflicting_attestation(obj) {
        return "surface_attestation_conflict";
    }
    let Some(foreground) = ["foregroundBundle", "foreground_bundle"]
        .iter()
        .find_map(|key| obj.get(*key)?.as_str())
        .map(str::trim)
        .filter(|bundle| !bundle.is_empty())
    else {
        return "foreground_bundle_missing";
    };
    if is_true(FOREGROUND_MISMATCH_KEY) {
        return "foreground_bundle_mismatch";
    }
    let banner = |name: &str| {
        obj.get("banners")
            .and_then(Value::as_array)
            .is_some_and(|banners| banners.iter().any(|b| b.as_str() == Some(name)))
    };
    let trigger = obj.get("curtainTrigger").and_then(Value::as_str);
    let timed_out = matches!(trigger, Some("ax_timeout" | "ax_tree_timeout"));
    let cut_short = is_true("truncated")
        || banner("ax_tree_truncated")
        || matches!(trigger, Some("ax_tree_truncated" | "ax_tree_too_large"));
    // SpringBoard beside the app may mean an unfinished Simulator dialog scan.
    let shell_beside_app = !foreground.eq_ignore_ascii_case(SYSTEM_SHELL)
        && obj
            .get("allBundles")
            .and_then(Value::as_array)
            .is_some_and(|all| {
                all.iter()
                    .filter_map(Value::as_str)
                    .any(|bundle| bundle.eq_ignore_ascii_case(SYSTEM_SHELL))
            });
    if shell_beside_app && (cut_short || timed_out) {
        return "system_layer_unread";
    }
    if timed_out {
        return "accessibility_tree_timeout";
    }
    if cut_short {
        return "accessibility_tree_truncated";
    }
    if is_true("transientTransition") {
        return "window_transition";
    }
    if !obj.get("locked").is_some_and(Value::is_boolean) {
        return "lock_state_unknown";
    }
    window_gap(detail).map_or("attestation_missing", |gap| gap.token)
}
