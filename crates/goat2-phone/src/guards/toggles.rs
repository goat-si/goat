//! Opt into Tier A (`blockSensitiveApps`) and the Android `FLAG_SECURE` curtain
//! (`phoneSecureScreenCurtain`) in Settings > Devices. Tier-0
//! ([super::IMMUTABLE_PROTECTED_PHONE_BUNDLES]), lock, password, secret-fill, taint and host
//! curtain guards always apply.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde_json::{Map, Value};

use super::ProtectedAppsConfig;

/// The `agent-iphone serve` switch that turns the sidecar's own Tier A sensitive-app denylist off.
pub const ALLOW_SENSITIVE_APPS_ARG: &str = "--allow-sensitive-apps";

/// Since v0.1.0-alpha.19, permit unlocked Android windows flagged only by `FLAG_SECURE`.
pub const ALLOW_FLAG_SECURE_ARG: &str = "--allow-flag-secure";

/// Signals for windows left uncurtained by [ALLOW_FLAG_SECURE_ARG].
const ALLOWED_BY_HOST_SIGNALS: &[&str] =
    &["flagSecureAllowedByHost", "flag_secure_allowed_by_host"];

const FLAG_SECURE_WINDOW_KEYS: &[&str] = &["flagSecureWindow", "flag_secure_window"];

/// Banners that mean an Android window carries `FLAG_SECURE` (or the black frame it causes).
const FLAG_SECURE_BANNERS: &[&str] = &[
    "flag_secure_window",
    "secure_surface_blackout",
    "dex_window_secure_reflection",
];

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

/// Adapter, transport and daemon share both guards, off by default.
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

    pub fn protected_apps(&self) -> Arc<ProtectedAppsConfig> {
        let apps = self
            .protected_apps
            .read()
            .unwrap_or_else(|p| p.into_inner());
        Arc::clone(&apps)
    }

    /// Live exclusions affect only the host. The enabled sidecar keeps its full denylist.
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

    /// Changed `serve` arguments force a restart before the next request.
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

    /// Reject replies still honoring [ALLOW_FLAG_SECURE_ARG] after the curtain is enabled.
    pub fn reply_skips_curtain(&self, result: Option<&Value>) -> bool {
        self.secure_screen_curtain() && result.is_some_and(raises_allowed_by_host)
    }

    /// With the curtain off, relax only isolated Android `FLAG_SECURE` findings on confirmed or
    /// bare observations. Expose `flagSecureWindow` and `flagSecureAllowedByHost` even for
    /// sidecar-relaxed frames. Preserve refusals and contradictory top-level fields.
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

/// Only process confirmed or verdict-less details with clear top-level fields.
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

/// Explain missing images without changing `secureScreenDetected` or `privacyCurtainActive`.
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

/// Explicit denial of a window overrides host permission.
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

/// Find any [ALLOWED_BY_HOST_SIGNALS] key whose value is neither false nor null.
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

/// Relax only positive Android `FLAG_SECURE` evidence with `locked: false`, no password, secure
/// element, mask or transient curtain, and no other banners or raised signals. Unknown shapes keep
/// the curtain. Clear secure and curtain flags and remove matching signals and banners even on
/// already relaxed replies so waits can settle. Report the window via `flagSecureWindow` and the
/// return value.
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

/// Accept only nested `FLAG_SECURE` signals and summaries. Unknown shapes fail.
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
