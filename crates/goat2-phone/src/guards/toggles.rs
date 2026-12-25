//! Opt-in Phone Use guards (owner 2026-12-19). The Tier A sensitive-app denylist and the Android
//! `FLAG_SECURE` privacy curtain stay off until a person turns them on in Settings > Devices
//! (`blockSensitiveApps`, `phoneSecureScreenCurtain`). Turned on, each is enforced exactly as before.
//! The immutable Tier-0 floor ([super::IMMUTABLE_PROTECTED_PHONE_BUNDLES]) is denied either way
//! ([super::DenylistPolicyGuard::gated_by]).
//! Lock screens, password fields, secret fills, taint and the host curtain (pause, emergency stop,
//! protected steps) are never relaxed here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde_json::{Map, Value};

use super::ProtectedAppsConfig;

/// The `agent-iphone serve` switch that turns the sidecar's own Tier A sensitive-app denylist off.
pub const ALLOW_SENSITIVE_APPS_ARG: &str = "--allow-sensitive-apps";

/// The `agent-iphone serve` switch (v0.1.0-alpha.19 and later) that stops the sidecar raising its
/// privacy curtain for an unlocked Android `FLAG_SECURE` window alone.
pub const ALLOW_FLAG_SECURE_ARG: &str = "--allow-flag-secure";

/// `curtainSignals` keys a sidecar started with [ALLOW_FLAG_SECURE_ARG] raises for a
/// `FLAG_SECURE` window it left uncurtained.
const ALLOWED_BY_HOST_SIGNALS: &[&str] =
    &["flagSecureAllowedByHost", "flag_secure_allowed_by_host"];

/// Top-level keys that name a `FLAG_SECURE` window.
const FLAG_SECURE_WINDOW_KEYS: &[&str] = &["flagSecureWindow", "flag_secure_window"];

/// Banners that mean an Android window carries `FLAG_SECURE` (or the black frame it causes).
const FLAG_SECURE_BANNERS: &[&str] = &[
    "flag_secure_window",
    "secure_surface_blackout",
    "dex_window_secure_reflection",
];

/// `curtainSignals` keys that mean the same.
const FLAG_SECURE_SIGNALS: &[&str] = &[
    "flag_secure",
    "flagSecure",
    "window_flag_secure",
    "windowFlagSecure",
    "s1WindowManagerFlagSecure",
    "s1DexWindowSecure",
    "s4BlackFrameWhileDisplayOn",
    "flagSecureWindow",
    "flag_secure_window",
];

/// Raised `curtainSignals` entries that only summarize the others.
const SUMMARY_SIGNALS: &[&str] = &[
    "secureScreenDetected",
    "privacyCurtainActive",
    "systemPickerAllowlisted",
    "flagSecureAllowedByHost",
    "flag_secure_allowed_by_host",
];

/// `curtainSignals` lists that only name the `FLAG_SECURE` windows found.
const FLAG_SECURE_LISTS: &[&str] = &["s1DexSecureWindowPackages"];

/// `curtainSignals` counters that only say how often a read was retried.
const COUNT_SIGNALS: &[&str] = &["nullRootRetries"];

/// `curtainSignals.fired` labels of the `FLAG_SECURE` probes (S1 window flags, S4 black frame).
const FLAG_SECURE_FIRED: &[&str] = &["S1", "S4"];

/// A person's Phone Use guard choices, shared by the adapter, its sidecar transport and the
/// supervised sidecar daemon. Both default to off.
#[derive(Debug, Default)]
pub struct PhoneGuardToggles {
    block_sensitive_apps: AtomicBool,
    secure_screen_curtain: AtomicBool,
    protected_apps: RwLock<Arc<ProtectedAppsConfig>>,
}

impl PhoneGuardToggles {
    pub fn new(block_sensitive_apps: bool, secure_screen_curtain: bool) -> Self {
        Self {
            block_sensitive_apps: AtomicBool::new(block_sensitive_apps),
            secure_screen_curtain: AtomicBool::new(secure_screen_curtain),
            protected_apps: RwLock::default(),
        }
    }

    /// The person's own additions to and exclusions from the protected apps.
    pub fn protected_apps(&self) -> Arc<ProtectedAppsConfig> {
        let apps = self
            .protected_apps
            .read()
            .unwrap_or_else(|p| p.into_inner());
        Arc::clone(&apps)
    }

    /// Follows a changed list at once. Exclusions relax this host's guards only: the sidecar keeps
    /// its own whole list while `blockSensitiveApps` is on ([Self::serve_args]).
    pub fn set_protected_apps(&self, apps: ProtectedAppsConfig) {
        *self
            .protected_apps
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Arc::new(apps.normalized());
    }

    pub fn block_sensitive_apps(&self) -> bool {
        self.block_sensitive_apps.load(Ordering::Acquire)
    }

    pub fn set_block_sensitive_apps(&self, on: bool) {
        self.block_sensitive_apps.store(on, Ordering::Release);
    }

    pub fn secure_screen_curtain(&self) -> bool {
        self.secure_screen_curtain.load(Ordering::Acquire)
    }

    pub fn set_secure_screen_curtain(&self, on: bool) {
        self.secure_screen_curtain.store(on, Ordering::Release);
    }

    /// Extra `agent-iphone serve` arguments. A running sidecar started with other arguments is
    /// restarted before its next request, so turning a guard on reaches the sidecar at once.
    pub fn serve_args(&self) -> Vec<&'static str> {
        let mut args = Vec::new();
        if !self.block_sensitive_apps() {
            args.push(ALLOW_SENSITIVE_APPS_ARG);
        }
        if !self.secure_screen_curtain() {
            args.push(ALLOW_FLAG_SECURE_ARG);
        }
        args
    }

    /// True when the curtain is on but a sidecar reply says the sidecar left a `FLAG_SECURE`
    /// window uncurtained (it was started with [ALLOW_FLAG_SECURE_ARG] before the person opted in).
    /// The transport refuses such a reply.
    pub fn reply_skips_curtain(&self, result: Option<&Value>) -> bool {
        self.secure_screen_curtain() && result.is_some_and(raises_allowed_by_host)
    }

    /// Applies the curtain choice to one sidecar RPC result: with the curtain off, a confirmed
    /// receipt (or bare observation) whose only security finding is Android `FLAG_SECURE` reads
    /// as an unsecured screen. A `FLAG_SECURE` window is also named at the top level
    /// (`flagSecureWindow`, `flagSecureAllowedByHost`), even when the sidecar relaxed the reply
    /// itself. Refused receipts and contradictory top-level fields are left alone.
    pub fn relax_sidecar_result(&self, result: Option<&mut Value>) {
        if self.secure_screen_curtain() {
            return;
        }
        let Some(result) = result else {
            return;
        };
        relax_receipt(result);
        if let Some(Value::Array(receipts)) = result.get_mut("receipts") {
            receipts.iter_mut().for_each(relax_receipt);
        }
    }
}

/// One receipt: only a confirmed (or verdict-less) one, and its `detail` only while the receipt's
/// own top-level security fields are clear.
fn relax_receipt(receipt: &mut Value) {
    if receipt
        .get("verdict")
        .is_some_and(|v| v.as_str() != Some("confirmed"))
    {
        return;
    }
    relax_flag_secure(receipt);
    promote_flag_secure_facts(receipt);
    if top_level_blocks(receipt) {
        return;
    }
    if let Some(detail) = receipt.get_mut("detail") {
        relax_flag_secure(detail);
        promote_flag_secure_facts(detail);
    }
}

/// Names a `FLAG_SECURE` window the host allows at the top level of an Android observation, so a
/// reader can tell why the picture is missing. These are facts only: the enforcement fields
/// (`secureScreenDetected`, `privacyCurtainActive`) are never touched here.
fn promote_flag_secure_facts(detail: &mut Value) {
    let Some(obj) = detail.as_object_mut() else {
        return;
    };
    if !is_android(obj) || !reports_flag_secure(obj) {
        return;
    }
    obj.insert("flagSecureWindow".to_owned(), Value::Bool(true));
    obj.insert("flagSecureAllowedByHost".to_owned(), Value::Bool(true));
}

fn is_android(obj: &Map<String, Value>) -> bool {
    obj.get("platform")
        .and_then(Value::as_str)
        .is_some_and(|p| p.to_ascii_lowercase().contains("android"))
}

/// Whether the banners, the `curtainSignals` or the top level report a `FLAG_SECURE` window.
fn reports_flag_secure(obj: &Map<String, Value>) -> bool {
    let raised = |keys: &[&str]| keys.iter().any(|k| obj.get(*k) == Some(&Value::Bool(true)));
    let window_denied = FLAG_SECURE_WINDOW_KEYS
        .iter()
        .any(|k| obj.get(*k) == Some(&Value::Bool(false)));
    raised(FLAG_SECURE_WINDOW_KEYS)
        // Alone, the host's permission does not outweigh an explicit "no such window".
        || (raised(ALLOWED_BY_HOST_SIGNALS) && !window_denied)
        || obj
            .get("banners")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|b| b.as_str().is_some_and(is_flag_secure_banner))
            })
        || obj
            .get("curtainSignals")
            .and_then(Value::as_object)
            .is_some_and(|signals| signals_report_flag_secure(signals, window_denied))
}

/// `window_denied` is the top level's explicit "no such window": the host's permission alone does not
/// outweigh it.
fn signals_report_flag_secure(map: &Map<String, Value>, window_denied: bool) -> bool {
    map.iter().any(|(key, value)| match value {
        Value::Bool(true) => {
            FLAG_SECURE_SIGNALS.contains(&key.as_str())
                || (!window_denied && ALLOWED_BY_HOST_SIGNALS.contains(&key.as_str()))
        }
        Value::Object(inner) => signals_report_flag_secure(inner, window_denied),
        Value::Array(items) if key == "fired" => items
            .iter()
            .any(|i| i.as_str().is_some_and(is_flag_secure_fired)),
        _ => false,
    })
}

fn is_flag_secure_fired(label: &str) -> bool {
    FLAG_SECURE_FIRED
        .iter()
        .any(|f| label.eq_ignore_ascii_case(f))
}

/// True when any object in `value` carries an [ALLOWED_BY_HOST_SIGNALS] key that is not
/// false or null.
fn raises_allowed_by_host(value: &Value) -> bool {
    match value {
        Value::Object(obj) => obj.iter().any(|(key, v)| {
            (ALLOWED_BY_HOST_SIGNALS.contains(&key.as_str())
                && !matches!(v, Value::Null | Value::Bool(false)))
                || raises_allowed_by_host(v)
        }),
        Value::Array(items) => items.iter().any(raises_allowed_by_host),
        _ => false,
    }
}

/// True when a receipt's own fields report (or garble) any security finding.
fn top_level_blocks(receipt: &Value) -> bool {
    let Some(obj) = receipt.as_object() else {
        return true;
    };
    [
        "secureScreenDetected",
        "privacyCurtainActive",
        "hasPasswordField",
        "has_password_field",
    ]
    .iter()
    .any(|k| flag(obj, k) != Some(false))
        || obj.get("locked").is_some_and(|l| l != &Value::Bool(false))
        || obj
            .get("banners")
            .is_some_and(|b| b.as_array().is_none_or(|items| !items.is_empty()))
}

/// Rewrites one observation-shaped detail in place when its only security finding is Android
/// `FLAG_SECURE`: `secureScreenDetected` and `privacyCurtainActive` become false, the
/// `FLAG_SECURE` banners and signals are dropped, and `flagSecureWindow: true` says why the
/// picture may be black. A reply the sidecar already relaxed gets the same cleanup, so a leftover
/// `FLAG_SECURE` banner or signal cannot hold a wait. Returns whether it found such a window.
///
/// It changes nothing unless the detail names an Android platform, reports `locked: false`, has
/// no password field, secure element, masked region or transient curtain, carries positive
/// `FLAG_SECURE` evidence, and every other banner or raised signal is one of the `FLAG_SECURE`
/// ones. A value of an unknown shape anywhere in those fields keeps the curtain.
pub fn relax_flag_secure(detail: &mut Value) -> bool {
    let Some(obj) = detail.as_object_mut() else {
        return false;
    };
    let (Some(secure), Some(curtain)) = (
        flag(obj, "secureScreenDetected"),
        flag(obj, "privacyCurtainActive"),
    ) else {
        return false;
    };
    // Already relaxed by the sidecar: both flags explicitly false. Absent ones stay unknown.
    let pre_relaxed = ["secureScreenDetected", "privacyCurtainActive"]
        .iter()
        .all(|k| obj.get(*k) == Some(&Value::Bool(false)));
    if !is_android(obj)
        || !(secure || curtain || pre_relaxed)
        || obj.get("locked") != Some(&Value::Bool(false))
    {
        return false;
    }
    let other_findings = [
        "hasPasswordField",
        "has_password_field",
        "transientTransition",
        "transient_transition",
        "elementsMalformed",
    ];
    if other_findings.iter().any(|k| flag(obj, k) != Some(false))
        || !regions_empty(obj.get("maskedRegions"))
        || !elements_clear(obj.get("elements"))
    {
        return false;
    }
    let Some(banner_evidence) = banners_only_flag_secure(obj.get("banners")) else {
        return false;
    };
    let Some(signal_evidence) = signals_only_flag_secure(obj.get("curtainSignals")) else {
        return false;
    };
    if !banner_evidence && !signal_evidence {
        return false;
    }
    if let Some(Value::Array(banners)) = obj.get_mut("banners") {
        banners.retain(|b| !b.as_str().is_some_and(is_flag_secure_banner));
    }
    if let Some(Value::Object(signals)) = obj.get_mut("curtainSignals") {
        clear_flag_secure_signals(signals);
    }
    obj.insert("secureScreenDetected".to_owned(), Value::Bool(false));
    obj.insert("privacyCurtainActive".to_owned(), Value::Bool(false));
    obj.insert("flagSecureWindow".to_owned(), Value::Bool(true));
    true
}

/// `Some(value)` for an absent, null or boolean flag; `None` for any other shape.
fn flag(obj: &Map<String, Value>, key: &str) -> Option<bool> {
    match obj.get(key) {
        None | Some(Value::Null) => Some(false),
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => None,
    }
}

fn regions_empty(regions: Option<&Value>) -> bool {
    match regions {
        None | Some(Value::Null) => true,
        Some(Value::Array(items)) => items.is_empty(),
        Some(_) => false,
    }
}

/// No element is (or might be) a secure field.
fn elements_clear(elements: Option<&Value>) -> bool {
    match elements {
        None | Some(Value::Null) => true,
        Some(Value::Array(items)) => items.iter().all(|el| {
            el.as_object().is_some_and(|o| {
                flag(o, "isSecure") == Some(false) && flag(o, "is_secure") == Some(false)
            })
        }),
        Some(_) => false,
    }
}

fn is_flag_secure_banner(banner: &str) -> bool {
    FLAG_SECURE_BANNERS
        .iter()
        .any(|b| banner.eq_ignore_ascii_case(b))
}

/// `Some(evidence)` when every banner is a `FLAG_SECURE` one; `None` for any other or malformed banner.
fn banners_only_flag_secure(banners: Option<&Value>) -> Option<bool> {
    match banners {
        None | Some(Value::Null) => Some(false),
        Some(Value::Array(items)) => {
            if items
                .iter()
                .all(|item| item.as_str().is_some_and(is_flag_secure_banner))
            {
                Some(!items.is_empty())
            } else {
                None
            }
        }
        Some(_) => None,
    }
}

/// `Some(evidence)` when every raised `curtainSignals` entry, at any depth, is a `FLAG_SECURE`
/// one or a summary of them; `None` for any other raised signal or a value of an unknown shape.
fn signals_only_flag_secure(signals: Option<&Value>) -> Option<bool> {
    match signals {
        None | Some(Value::Null) => Some(false),
        Some(Value::Object(map)) => scan_signals(map),
        Some(_) => None,
    }
}

fn scan_signals(map: &Map<String, Value>) -> Option<bool> {
    let mut evidence = false;
    for (key, value) in map {
        let key = key.as_str();
        match value {
            Value::Bool(true) if FLAG_SECURE_SIGNALS.contains(&key) => evidence = true,
            Value::Bool(true) if SUMMARY_SIGNALS.contains(&key) => {}
            Value::Bool(false) | Value::Null => {}
            Value::Object(inner) => evidence |= scan_signals(inner)?,
            Value::Array(items) if FLAG_SECURE_LISTS.contains(&key) => {
                if !items.iter().all(Value::is_string) {
                    return None;
                }
            }
            Value::Array(items) if key == "fired" => {
                if !items
                    .iter()
                    .all(|i| i.as_str().is_some_and(is_flag_secure_fired))
                {
                    return None;
                }
                evidence |= !items.is_empty();
            }
            Value::Array(items) if items.is_empty() => {}
            Value::String(reason) if key == "reason" && is_flag_secure_reason(reason) => {}
            Value::Number(_) if COUNT_SIGNALS.contains(&key) => {}
            _ => return None,
        }
    }
    Some(evidence)
}

fn is_flag_secure_reason(reason: &str) -> bool {
    is_flag_secure_banner(reason)
        || FLAG_SECURE_SIGNALS
            .iter()
            .any(|s| reason.eq_ignore_ascii_case(s))
}

fn clear_flag_secure_signals(map: &mut Map<String, Value>) {
    for (key, value) in map.iter_mut() {
        match value {
            Value::Bool(true) if FLAG_SECURE_SIGNALS.contains(&key.as_str()) => {
                *value = Value::Bool(false);
            }
            Value::Bool(true) if key == "secureScreenDetected" || key == "privacyCurtainActive" => {
                *value = Value::Bool(false);
            }
            Value::Object(inner) => clear_flag_secure_signals(inner),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "toggles_tests.rs"]
mod tests;
