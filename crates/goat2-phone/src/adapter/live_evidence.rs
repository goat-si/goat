//! What a live foreground read still says when its accessibility tree could not be read. The Home
//! escape ([super::home_escape]) trusts none of it on its own: any app or security finding named
//! here has to be screened before the press goes out.

use serde_json::{Map, Value};

use crate::guards::reports_device_locked;
use crate::wait::{HARD_SECURITY_BANNERS, HARD_SECURITY_SIGNAL_KEYS};

const TRIGGER_KEYS: &[&str] = &["curtainTrigger", "curtain_trigger"];
const CURTAIN_KEYS: &[&str] = &["privacyCurtainActive", "privacy_curtain_active"];
const SECURE_SCREEN_KEYS: &[&str] = &["secureScreenDetected", "secure_screen_detected"];
const PASSWORD_KEYS: &[&str] = &["hasPasswordField", "has_password_field"];
const PAUSED_KEYS: &[&str] = &["controlPaused", "control_paused"];

/// Banner, trigger and signal names that are findings here on top of the ones `phone.waitStable`
/// refuses.
const MORE_FINDINGS: &[&str] = &[
    "secure_screen",
    "secure_screen_detected",
    "secure_screen_active",
    "secure_overlay_detected",
    "protected_step",
    "excluded_app",
    "sensitive_app_blocked",
    "unidentified_pane_fail_closed",
    "secret_entry",
    "secret_entry_hold",
    "emergency_stop",
    "paused",
    "control_paused",
    "device_paused",
    "lock_overlay_detected",
];

/// Not a finding: an unreadable tree often leaves the lock state unknown too, and the escape asks
/// the daemon for it.
const LOCK_STATE_UNKNOWN: &str = "lock_state_unknown";

/// A refusal code and its reason.
pub(super) type Finding = (&'static str, String);

/// The apps and the security finding one live read reported.
#[derive(Debug, Clone, Default)]
pub(crate) struct LiveEvidence {
    pub(super) locked: Option<bool>,
    /// The foreground app and every other app reported on screen.
    pub(super) bundles: Vec<String>,
    pub(super) finding: Option<Finding>,
}

impl LiveEvidence {
    pub(super) fn from_payload(detail: &Value) -> Self {
        let Some(obj) = detail.as_object() else {
            return Self::default();
        };
        let (bundles, bundles_valid) = reported_bundles(obj);
        let finding = security_finding(obj).or_else(|| {
            (!bundles_valid).then(|| {
                (
                    "surface_metadata_invalid",
                    "the list of apps on screen had an unexpected JSON type".to_owned(),
                )
            })
        });
        Self {
            locked: if reports_device_locked(detail) {
                Some(true)
            } else {
                obj.get("locked").and_then(Value::as_bool)
            },
            bundles,
            finding,
        }
    }
}

/// True when the read reports its privacy curtain as up or down at all.
pub(super) fn reports_curtain(detail: &Value) -> bool {
    CURTAIN_KEYS
        .iter()
        .any(|key| detail.get(*key).is_some_and(Value::is_boolean))
}

/// True when the read names a curtain trigger, and it only says the app's accessibility tree could
/// not be read. A trigger of any other name or type is another curtain.
fn trigger_is_unreadable_tree(obj: &Map<String, Value>) -> bool {
    let mut triggers = TRIGGER_KEYS
        .iter()
        .filter_map(|key| obj.get(*key))
        .peekable();
    triggers.peek().is_some()
        && triggers.all(|trigger| {
            trigger.as_str().is_some_and(|s| {
                matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "ax_timeout"
                        | "ax_tree_timeout"
                        | "ax_tree_too_large"
                        | "ax_tree_truncated"
                        | "transient_ax_unknown"
                        | "screen_not_readable"
                )
            })
        })
}

/// [trigger_is_unreadable_tree] for a whole read.
pub(super) fn curtain_is_unreadable_tree(detail: &Value) -> bool {
    detail.as_object().is_some_and(trigger_is_unreadable_tree)
}

/// The apps named by `foregroundBundle` and `allBundles`, and whether the list was well formed.
fn reported_bundles(obj: &Map<String, Value>) -> (Vec<String>, bool) {
    let mut bundles = Vec::new();
    let mut valid = true;
    let mut push = |value: &Value| match value {
        Value::Null => {}
        Value::String(s) if s.trim().is_empty() => {}
        Value::String(s) => bundles.push(s.trim().to_owned()),
        _ => valid = false,
    };
    for key in ["foregroundBundle", "foreground_bundle"] {
        obj.get(key).into_iter().for_each(&mut push);
    }
    for key in ["allBundles", "all_bundles"] {
        match obj.get(key) {
            Some(Value::Array(items)) => items.iter().for_each(&mut push),
            // A list of another type names nothing that can be screened.
            Some(Value::String(_)) => push(&Value::Bool(false)),
            Some(other) => push(other),
            None => {}
        }
    }
    (bundles, valid)
}

/// Any value but an absent, null or false one, so a malformed flag counts as raised.
fn raised(obj: &Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter()
        .filter_map(|key| obj.get(*key))
        .any(|v| !matches!(v, Value::Null | Value::Bool(false)))
}

fn security_finding(obj: &Map<String, Value>) -> Option<Finding> {
    if raised(obj, SECURE_SCREEN_KEYS) {
        return Some((
            "secure_screen_detected",
            "secure screen detected before mutating action".to_owned(),
        ));
    }
    if raised(obj, PASSWORD_KEYS) {
        return Some((
            "secure_screen_detected",
            "password field on screen before mutating action".to_owned(),
        ));
    }
    let named = |name: &str| {
        (
            "privacy_curtain_active",
            format!("the phone reported {name} before mutating action"),
        )
    };
    if raised(obj, PAUSED_KEYS) {
        return Some(named("control_paused"));
    }
    let trigger = TRIGGER_KEYS
        .iter()
        .filter_map(|key| obj.get(*key)?.as_str())
        .find_map(finding_name);
    if let Some(name) = trigger
        .or_else(|| banner_finding(obj.get("banners")))
        .or_else(|| {
            ["curtainSignals", "curtain_signals"]
                .iter()
                .find_map(|key| match obj.get(*key) {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(signals)) => signal_finding(signals),
                    Some(_) => Some("malformed curtain signals"),
                })
        })
    {
        return Some(named(name));
    }
    (raised(obj, CURTAIN_KEYS) && !trigger_is_unreadable_tree(obj))
        .then(|| named("its privacy curtain up"))
}

fn squash(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The known finding `name` stands for, in camelCase or snake_case.
fn finding_name(name: &str) -> Option<&'static str> {
    let name = squash(name);
    HARD_SECURITY_BANNERS
        .iter()
        .chain(HARD_SECURITY_SIGNAL_KEYS)
        .chain(MORE_FINDINGS)
        .copied()
        .find(|known| *known != LOCK_STATE_UNKNOWN && squash(known) == name)
}

fn banner_finding(banners: Option<&Value>) -> Option<&'static str> {
    match banners {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => items.iter().find_map(|item| match item.as_str() {
            Some(banner) => finding_name(banner),
            None => Some("malformed banners"),
        }),
        Some(_) => Some("malformed banners"),
    }
}

/// A raised finding in `curtainSignals`, at any depth.
fn signal_finding(signals: &Map<String, Value>) -> Option<&'static str> {
    signals.iter().find_map(|(key, value)| match value {
        Value::Null | Value::Bool(false) => None,
        Value::Object(inner) => signal_finding(inner),
        Value::String(name) if ["curtaintrigger", "reason"].contains(&squash(key).as_str()) => {
            finding_name(name)
        }
        Value::String(s) if s.is_empty() => None,
        Value::Array(items) if items.is_empty() => None,
        // S2 is the lock screen or biometric prompt probe.
        Value::Array(items) if key == "fired" => items
            .iter()
            .any(|i| i.as_str().is_some_and(|s| s.eq_ignore_ascii_case("S2")))
            .then_some("keyguard"),
        _ => finding_name(key),
    })
}
