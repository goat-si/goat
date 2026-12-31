//! Check secondary surfaces that the foreground denylist cannot see.

use serde_json::Value;

use super::policy::DenylistPolicyGuard;

/// Structured sensitive-surface leak refusal produced before releasing pixels or dispatching input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensitiveSurfaceLeak {
    pub code: &'static str,
    pub reason: &'static str,
}

const SYSTEM_UI_BUNDLES: &[&str] = &["com.android.systemui"];

const LAUNCHER_OR_SWITCHER_PREFIXES: &[&str] = &[
    "com.android.launcher",
    "com.google.android.apps.nexuslauncher",
    "com.sec.android.app.launcher",
    "com.miui.home",
    "com.oneplus.launcher",
    "com.oppo.launcher",
    "com.apple.springboard",
];

/// iOS may name an overlay's host only in the visible app list.
struct SystemSurface {
    /// The processes that draw it, in lowercase. Each one is on the immutable protected floor.
    hosts: &'static [&'static str],
    reason: &'static str,
}

const SYSTEM_SURFACES: &[SystemSurface] = &[
    SystemSurface {
        hosts: &["com.apple.ios.storekituiservice"],
        reason: "an App Store purchase sheet is on screen",
    },
    SystemSurface {
        hosts: &["com.apple.passbookuiservice"],
        reason: "an Apple Pay or Wallet sheet is on screen",
    },
    SystemSurface {
        hosts: &["com.apple.passbook", "com.apple.wallet"],
        reason: "Wallet is on screen",
    },
    SystemSurface {
        hosts: &[
            "com.apple.authkitui",
            "com.apple.coreauthui",
            "com.apple.localauthentication",
            "com.apple.localauthenticationui",
            "com.apple.securityagent",
        ],
        reason: "a system sign-in or authentication prompt is on screen",
    },
    SystemSurface {
        hosts: &["com.apple.keychainaccess", "com.apple.passwords"],
        reason: "a system password manager is on screen",
    },
];

/// Foreground system apps fall under the app policy with the same refusal code.
fn system_surface_over_app(
    obj: &serde_json::Map<String, Value>,
    fg: Option<&str>,
) -> Option<&'static SystemSurface> {
    ["allBundles", "all_bundles"]
        .iter()
        .filter_map(|key| obj.get(*key)?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|bundle| !fg.is_some_and(|fg| fg.eq_ignore_ascii_case(bundle)))
        .find_map(|bundle| {
            SYSTEM_SURFACES.iter().find(|surface| {
                surface
                    .hosts
                    .iter()
                    .any(|host| host.eq_ignore_ascii_case(bundle))
            })
        })
}

const DISPLAY_STATE_KEYS: &[&str] = &[
    "displayState",
    "display_state",
    "backlightState",
    "backlight_state",
];

/// A noninteractive display overrides stale accessibility data. Ignore missing, empty or unknown
/// states. Otherwise the least interactive layer wins.
fn display_not_interactive(obj: &serde_json::Map<String, Value>) -> bool {
    let signals = ["lockStateSignals", "lock_state_signals"]
        .iter()
        .filter_map(|key| obj.get(*key)?.as_object());
    std::iter::once(obj)
        .chain(signals)
        .flat_map(|layer| DISPLAY_STATE_KEYS.iter().filter_map(|key| layer.get(*key)))
        .any(|state| match state {
            Value::Null => false,
            Value::String(state) => {
                let state: String = state
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect::<String>()
                    .to_ascii_lowercase();
                !matches!(
                    state.as_str(),
                    "activeon" | "active" | "on" | "unknown" | ""
                )
            }
            _ => true,
        })
}

/// Whether a live read shows a locked phone, by its lock flag or by its display.
pub(crate) fn reports_device_locked(detail: &Value) -> bool {
    detail.as_object().is_some_and(|obj| {
        obj.get("locked") == Some(&Value::Bool(true)) || display_not_interactive(obj)
    })
}

const SENSITIVE_NOTIFICATION_TOKENS: &[&str] = &[
    "verification code",
    "one-time passcode",
    "one-time code",
    "otp",
    "2fa",
    "security code",
    "passcode",
    "인증번호",
    "보안코드",
    "비밀번호",
    "일회용",
];

fn bool_field(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter()
        .any(|k| obj.get(*k).and_then(Value::as_bool) == Some(true))
}

fn str_field<'a>(obj: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

const AREA_KEYS: [&str; 3] = ["visibleArea", "visible_area", "area"];
const BOX_KEYS: [&str; 2] = ["bounds", "bbox"];

fn has_positive_visible_area(entry: &Value) -> bool {
    let Some(obj) = entry.as_object() else {
        return true;
    };
    // Missing geometry or any positive alias outweighs a zero area.
    let mut known = false;
    for area in AREA_KEYS.iter().filter_map(|key| obj.get(*key)?.as_f64()) {
        if area > 0.0 {
            return true;
        }
        known = true;
    }
    for bounds in BOX_KEYS.iter().filter_map(|key| obj.get(*key)) {
        if let (Some(w), Some(h)) = (
            bounds.get("width").and_then(Value::as_f64),
            bounds.get("height").and_then(Value::as_f64),
        ) {
            if w > 0.0 && h > 0.0 {
                return true;
            }
            known = true;
        }
    }
    !known
}

const IDENTITY_KEYS: [&str; 7] = [
    "bundleId",
    "bundle_id",
    "packageName",
    "package_name",
    "package",
    "appId",
    "app_id",
];

/// Check both the SystemUI host package and the represented app.
fn names_denied_app(guard: &DenylistPolicyGuard, entry: &Value) -> bool {
    if let Some(s) = entry.as_str() {
        return guard.is_denied(s);
    }
    entry.as_object().is_some_and(|obj| {
        IDENTITY_KEYS
            .iter()
            .filter_map(|key| obj.get(*key)?.as_str())
            .any(|bundle| guard.is_denied(bundle))
    })
}

fn entry_is_secure(entry: &Value) -> bool {
    entry.as_object().is_some_and(|obj| {
        bool_field(
            obj,
            &[
                "isSecure",
                "is_secure",
                "secure",
                "flagSecure",
                "flag_secure",
            ],
        )
    })
}

const LOCK_KEYS: &[&str] = &[
    "locked",
    "isLocked",
    "is_locked",
    "keyguard",
    "keyguardActive",
    "keyguard_active",
];

const SHADE_KEYS: &[&str] = &[
    "notificationShadeOpen",
    "notification_shade_open",
    "notificationCenterOpen",
    "notification_center_open",
    "shadeExpanded",
    "shade_expanded",
    "notificationCenterActive",
    "notification_center_active",
];

/// No key in `keys` is present with anything but an explicit `false`.
fn none_raised(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter()
        .filter_map(|key| obj.get(*key))
        .all(|v| v == &Value::Bool(false))
}

/// The screen explicitly reports `false` under at least one of `keys`, and nothing else there.
fn explicitly_clear(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter().any(|key| obj.contains_key(*key)) && none_raised(obj, keys)
}

/// Exclude banners, shades and lock-screen descendants even inside the status band.
fn mentions_heads_up_or_shade_parent(obj: &serde_json::Map<String, Value>) -> bool {
    let squash = |s: &str| {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    };
    obj.iter().any(|(key, value)| {
        let key = squash(key);
        if key.contains("headsup") {
            return value != &Value::Bool(false);
        }
        if key.starts_with("parent") || key.starts_with("ancestor") {
            let parent = squash(&value.to_string());
            return [
                "headsup",
                "banner",
                "shade",
                "notification",
                "keyguard",
                "lockscreen",
            ]
            .iter()
            .any(|token| parent.contains(token));
        }
        SURFACE_STRING_KEYS.iter().any(|k| squash(k) == key)
            && value
                .as_str()
                .is_some_and(|s| squash(s).contains("headsup"))
    })
}

/// Exempt only the 48dp Android band with known density and explicit unlocked, shade-closed
/// evidence. Malformed metadata exempts nothing.
fn status_icon_band(obj: &serde_json::Map<String, Value>, protected_context: bool) -> Option<f64> {
    // Android's own scale tops out at 4.0 (640 dpi). A larger number is a dpi value, not a scale.
    const MAX_DENSITY: f64 = 8.0;
    let android = obj.get("platform").is_none_or(|p| {
        p.as_str()
            .is_some_and(|p| p.to_ascii_lowercase().contains("android"))
    });
    if !android
        || protected_context
        || !explicitly_clear(obj, LOCK_KEYS)
        || !explicitly_clear(obj, SHADE_KEYS)
        || mentions_heads_up_or_shade_parent(obj)
    {
        return None;
    }
    let density = obj.get("density")?.as_f64()?;
    (density > 0.0 && density <= MAX_DENSITY).then_some(48.0 * density)
}

// Small previews resemble icons. Require SystemUI, a chrome role, no text and a complete box within
// the status band.
fn is_status_icon(entry: &Value, band: Option<f64>) -> bool {
    let (Some(obj), Some(band)) = (entry.as_object(), band) else {
        return false;
    };
    let drawn_by_system_ui = IDENTITY_KEYS
        .iter()
        .any(|key| is_system_ui_bundle(obj.get(*key).and_then(Value::as_str)));
    let chrome_role = |role: &str| {
        matches!(
            role,
            "status_bar_icon" | "status_bar" | "system_icon" | "icon"
        )
    };
    // A marker may corroborate chrome, but cannot override context or a conflicting role.
    if !drawn_by_system_ui
        || is_recents_or_switcher_context(obj)
        || is_lockscreen_or_shade_context(obj)
        || !none_raised(obj, LOCK_KEYS)
        || !none_raised(obj, SHADE_KEYS)
        || mentions_heads_up_or_shade_parent(obj)
        || ["isStatusBarIcon", "is_status_bar_icon"]
            .iter()
            .filter_map(|key| obj.get(*key))
            .any(|v| v.as_bool() != Some(true))
        || !str_field(obj, &["role", "type"]).is_some_and(chrome_role)
        || ["role", "type"]
            .iter()
            .filter_map(|key| obj.get(*key))
            .any(|v| !v.as_str().is_some_and(chrome_role))
        || entry_is_secure(entry)
        || bool_field(
            obj,
            &["isSensitive", "is_sensitive", "isPrivate", "is_private"],
        )
        || [
            "title",
            "text",
            "body",
            "value",
            "label",
            "contentDescription",
            "content_description",
        ]
        .iter()
        .any(|key| {
            obj.get(*key)
                .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
        })
    {
        return false;
    }
    let mut boxes = BOX_KEYS.iter().filter_map(|key| obj.get(*key)).peekable();
    boxes.peek().is_some() && boxes.all(|bounds| valid_icon_box(obj, bounds, band))
}

fn valid_icon_box(obj: &serde_json::Map<String, Value>, bounds: &Value, band: f64) -> bool {
    let [Some(x), Some(y), Some(w), Some(h)] =
        ["x", "y", "width", "height"].map(|key| bounds.get(key).and_then(Value::as_f64))
    else {
        return false;
    };
    x >= 0.0
        && y >= 0.0
        && w > 0.0
        && w <= band
        && h > 0.0
        && y + h <= band
        && AREA_KEYS
            .iter()
            .filter_map(|key| obj.get(*key))
            .all(|value| {
                value.as_f64().is_some_and(|area| {
                    area.is_finite() && area > 0.0 && area <= band * band && area <= w * h + 1.0
                })
            })
}

fn is_recents_or_switcher_context(obj: &serde_json::Map<String, Value>) -> bool {
    if bool_field(
        obj,
        &[
            "inRecents",
            "in_recents",
            "recentsActive",
            "recents_active",
            "recentsVisible",
            "recents_visible",
            "appSwitcherActive",
            "app_switcher_active",
        ],
    ) {
        return true;
    }
    surface_contains(obj, &["recents", "switcher", "overview"])
}

fn surface_contains(obj: &serde_json::Map<String, Value>, tokens: &[&str]) -> bool {
    SURFACE_STRING_KEYS
        .iter()
        .filter_map(|k| obj.get(*k)?.as_str())
        .any(|value| {
            let lower = value.to_ascii_lowercase();
            tokens.iter().any(|token| lower.contains(token))
        })
}

fn is_lockscreen_or_shade_context(obj: &serde_json::Map<String, Value>) -> bool {
    bool_field(obj, LOCK_KEYS)
        || surface_contains(
            obj,
            &["lockscreen", "lock_screen", "coversheet", "keyguard"],
        )
        || notification_shade_open(obj)
}

fn notification_shade_open(obj: &serde_json::Map<String, Value>) -> bool {
    bool_field(obj, SHADE_KEYS) || surface_contains(obj, &["shade", "notification"])
}

fn is_launcher_bundle(fg: Option<&str>) -> bool {
    let Some(fg) = fg else {
        return false;
    };
    let lower = fg.trim().to_ascii_lowercase();
    LAUNCHER_OR_SWITCHER_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn is_system_ui_bundle(fg: Option<&str>) -> bool {
    let Some(fg) = fg else {
        return false;
    };
    let lower = fg.trim().to_ascii_lowercase();
    SYSTEM_UI_BUNDLES.contains(&lower.as_str())
}

fn contains_sensitive_notification_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    SENSITIVE_NOTIFICATION_TOKENS
        .iter()
        .any(|tok| lower.contains(tok))
}

const SURFACE_BOOL_KEYS: &[&str] = &[
    "surfaceAttested",
    "surface_attested",
    "secureOverlay",
    "secure_overlay",
    "secureOverlayDetected",
    "secure_overlay_detected",
    "hasSecureOverlay",
    "has_secure_overlay",
    "recentsActive",
    "recents_active",
    "recentsVisible",
    "recents_visible",
    "inRecents",
    "in_recents",
    "appSwitcherActive",
    "app_switcher_active",
    "notificationShadeOpen",
    "notification_shade_open",
    "notificationCenterOpen",
    "notification_center_open",
    "notificationCenterActive",
    "notification_center_active",
    "shadeExpanded",
    "shade_expanded",
    "splitScreen",
    "split_screen",
    "multiWindow",
    "multi_window",
];

const SURFACE_ARRAY_KEYS: &[&str] = &[
    "windows",
    "visibleWindows",
    "visible_windows",
    "windowRegionRects",
    "window_region_rects",
    "visibleApps",
    "visible_apps",
    "visibleBundles",
    "visible_bundles",
    "splitScreenBundles",
    "split_screen_bundles",
    "recentApps",
    "recent_apps",
    "recents",
    "cards",
    "notifications",
    "activeNotifications",
    "active_notifications",
    "notificationPackages",
    "notification_packages",
    "overlayBundles",
    "overlay_bundles",
    "surfaceGaps",
];

const SURFACE_STRING_KEYS: &[&str] = &["surface", "systemSurface", "system_surface"];

pub(super) fn known_surface_field(name: &str) -> Option<&'static str> {
    [SURFACE_BOOL_KEYS, SURFACE_ARRAY_KEYS, SURFACE_STRING_KEYS]
        .iter()
        .flat_map(|keys| keys.iter())
        .copied()
        .find(|key| *key == name)
}

pub(super) fn malformed_surface_field(
    obj: &serde_json::Map<String, Value>,
) -> Option<&'static str> {
    let wrong = |keys: &[&'static str], fits: fn(&Value) -> bool| {
        keys.iter()
            .copied()
            .find(|key| obj.get(*key).is_some_and(|value| !fits(value)))
    };
    wrong(SURFACE_BOOL_KEYS, Value::is_boolean)
        .or_else(|| wrong(SURFACE_ARRAY_KEYS, Value::is_array))
        .or_else(|| wrong(SURFACE_STRING_KEYS, Value::is_string))
}

pub(super) fn conflicting_attestation(obj: &serde_json::Map<String, Value>) -> bool {
    matches!(
        (obj.get("surfaceAttested"), obj.get("surface_attested")),
        (Some(Value::Bool(camel)), Some(Value::Bool(snake))) if camel != snake
    )
}

fn has_malformed_surface_field(obj: &serde_json::Map<String, Value>) -> bool {
    malformed_surface_field(obj).is_some() || conflicting_attestation(obj)
}

fn has_unattested_surface(obj: &serde_json::Map<String, Value>) -> bool {
    obj.get("surfaceGaps")
        .and_then(Value::as_array)
        .is_some_and(|gaps| !gaps.is_empty())
        || ["surfaceAttested", "surface_attested"]
            .iter()
            .any(|k| obj.get(*k) == Some(&Value::Bool(false)))
}

/// Require `surfaceAttested: true` or typed windows, Recents, shade and secure-overlay fields.
/// Nulls, wrong types, conflicting aliases and explicit false attestation fail closed.
pub fn detail_has_attested_surface_metadata(detail: &Value) -> bool {
    let Some(obj) = detail.as_object() else {
        return false;
    };
    if has_malformed_surface_field(obj) || has_unattested_surface(obj) {
        return false;
    }

    if ["surfaceAttested", "surface_attested"]
        .iter()
        .any(|k| matches!(obj.get(*k), Some(Value::Bool(true))))
    {
        return true;
    }

    let has_windows = obj
        .get("visibleWindows")
        .or_else(|| obj.get("visible_windows"))
        .or_else(|| obj.get("windows"))
        .is_some_and(Value::is_array);
    let has_recents = obj
        .get("recentsActive")
        .or_else(|| obj.get("recents_active"))
        .or_else(|| obj.get("recentsVisible"))
        .or_else(|| obj.get("recents_visible"))
        .is_some_and(Value::is_boolean);
    let has_shade = obj
        .get("notificationShadeOpen")
        .or_else(|| obj.get("notification_shade_open"))
        .or_else(|| obj.get("notificationCenterActive"))
        .or_else(|| obj.get("notification_center_active"))
        .is_some_and(Value::is_boolean);
    let has_overlay = obj
        .get("secureOverlayDetected")
        .or_else(|| obj.get("secure_overlay_detected"))
        .or_else(|| obj.get("secureOverlay"))
        .or_else(|| obj.get("secure_overlay"))
        .is_some_and(Value::is_boolean);
    has_windows && has_recents && has_shade && has_overlay
}

/// Reject malformed or negative attestation (`surface_metadata_invalid`), noninteractive displays
/// (`device_locked`), protected system sheets, sensitive or secure windows and previews, overlays
/// and notification leaks including OTP text.
pub fn detect_sensitive_surface_leak(
    guard: &DenylistPolicyGuard,
    detail: &Value,
) -> Option<SensitiveSurfaceLeak> {
    detect_sensitive_surface_leak_inner(guard, detail, true)
        .map(|leak| name_unreadable_cause(guard, detail, leak))
}

/// For probes and retries, apply [`detect_sensitive_surface_leak`] except for plain
/// missing attestation or unresolved windows. Still reject malformed fields and leaks.
pub(crate) fn detect_sensitive_surface_leak_excluding_unattested(
    guard: &DenylistPolicyGuard,
    detail: &Value,
) -> Option<SensitiveSurfaceLeak> {
    detect_sensitive_surface_leak_inner(guard, detail, false)
        .map(|leak| name_unreadable_cause(guard, detail, leak))
}

/// Explain missing attestation by missing Developer Disk Image or lock. Leaks take priority.
fn name_unreadable_cause(
    guard: &DenylistPolicyGuard,
    detail: &Value,
    leak: SensitiveSurfaceLeak,
) -> SensitiveSurfaceLeak {
    let Some(obj) = detail.as_object() else {
        return leak;
    };
    if leak.code != "surface_metadata_invalid"
        || (!has_malformed_surface_field(obj)
            && detect_sensitive_surface_leak_inner(guard, detail, false).is_some())
    {
        return leak;
    }
    if crate::ios_diagnostics::reports_ddi_not_mounted(detail) {
        SensitiveSurfaceLeak {
            code: crate::ios_diagnostics::DDI_NOT_MOUNTED_CODE,
            reason: crate::ios_diagnostics::DDI_NOT_MOUNTED_REASON,
        }
    } else if bool_field(obj, LOCK_KEYS) {
        SensitiveSurfaceLeak {
            code: "device_locked",
            reason: "the phone is locked, so its surface could not be verified",
        }
    } else {
        leak
    }
}

fn detect_sensitive_surface_leak_inner(
    guard: &DenylistPolicyGuard,
    detail: &Value,
    reject_explicit_false_attestation: bool,
) -> Option<SensitiveSurfaceLeak> {
    let obj = detail.as_object()?;
    if display_not_interactive(obj) {
        return Some(SensitiveSurfaceLeak {
            code: "device_locked",
            reason: "the display is off, dimmed or on its always-on screen, so the phone counts as locked",
        });
    }
    if has_malformed_surface_field(obj) {
        return Some(SensitiveSurfaceLeak {
            code: "surface_metadata_invalid",
            reason: "surface metadata field had a null or unexpected JSON type",
        });
    }
    let fg = str_field(obj, &["foregroundBundle", "foreground_bundle"]);
    if let Some(surface) = system_surface_over_app(obj, fg) {
        return Some(SensitiveSurfaceLeak {
            code: "hard_denied_app",
            reason: surface.reason,
        });
    }
    if reject_explicit_false_attestation && has_unattested_surface(obj) {
        return Some(SensitiveSurfaceLeak {
            code: "surface_metadata_invalid",
            reason: "surface metadata was explicitly reported as unattested",
        });
    }

    if bool_field(
        obj,
        &[
            "secureOverlay",
            "secure_overlay",
            "secureOverlayDetected",
            "secure_overlay_detected",
            "hasSecureOverlay",
            "has_secure_overlay",
        ],
    ) {
        return Some(SensitiveSurfaceLeak {
            code: "secure_overlay_detected",
            reason: "a secure system or app overlay is active on screen",
        });
    }

    let in_overview = is_recents_or_switcher_context(obj) || is_launcher_bundle(fg);
    for key in ["recentApps", "recent_apps", "recents", "cards"] {
        if let Some(items) = obj.get(key).and_then(Value::as_array) {
            for item in items {
                if !has_positive_visible_area(item) {
                    continue;
                }
                let denied_bundle = names_denied_app(guard, item);
                if denied_bundle || entry_is_secure(item) {
                    return Some(SensitiveSurfaceLeak {
                        code: "recents_sensitive_preview",
                        reason: "a sensitive app preview is visible in Recents or app switcher",
                    });
                }
            }
        }
    }

    let locked_or_shaded = is_lockscreen_or_shade_context(obj) || is_system_ui_bundle(fg);
    let icon_band = status_icon_band(obj, in_overview || locked_or_shaded);
    for key in [
        "visibleWindows",
        "visible_windows",
        "windows",
        "visibleApps",
        "visible_apps",
        "visibleBundles",
        "visible_bundles",
        "splitScreenBundles",
        "split_screen_bundles",
    ] {
        if let Some(items) = obj.get(key).and_then(Value::as_array) {
            for item in items {
                if !has_positive_visible_area(item) {
                    continue;
                }
                let denied_bundle = names_denied_app(guard, item);
                if denied_bundle || entry_is_secure(item) {
                    if in_overview {
                        return Some(SensitiveSurfaceLeak {
                            code: "recents_sensitive_preview",
                            reason: "a sensitive app card is visible in Recents or launcher overview",
                        });
                    }
                    if is_status_icon(item, icon_band) {
                        continue;
                    }
                    return Some(SensitiveSurfaceLeak {
                        code: "sensitive_window_visible",
                        reason: "a sensitive app is visible in split-screen or multi-window mode",
                    });
                }
            }
        }
    }

    for key in [
        "notifications",
        "activeNotifications",
        "active_notifications",
        "overlayBundles",
        "overlay_bundles",
    ] {
        if let Some(items) = obj.get(key).and_then(Value::as_array) {
            for item in items {
                let denied_bundle = names_denied_app(guard, item);
                let flagged_sensitive = item.as_object().is_some_and(|m| {
                    bool_field(
                        m,
                        &[
                            "isSensitive",
                            "is_sensitive",
                            "isPrivate",
                            "is_private",
                            "isSecure",
                            "is_secure",
                        ],
                    )
                });
                let sensitive_text = item.as_object().is_some_and(|m| {
                    ["title", "text", "body", "label"]
                        .iter()
                        .filter_map(|k| m.get(*k).and_then(Value::as_str))
                        .any(contains_sensitive_notification_text)
                });
                if (denied_bundle && !is_status_icon(item, icon_band))
                    || flagged_sensitive
                    || (locked_or_shaded && sensitive_text)
                {
                    return Some(SensitiveSurfaceLeak {
                        code: "sensitive_notification_shade",
                        reason: "notification shade or overlay exposes sensitive app or authentication content",
                    });
                }
            }
        }
    }

    // Check denied apps everywhere, but read AX text as notifications only in a shade.
    let shade_open = notification_shade_open(obj) || is_system_ui_bundle(fg);
    if let Some(elements) = obj.get("elements").and_then(Value::as_array) {
        for el in elements {
            let Some(m) = el.as_object() else {
                continue;
            };
            if names_denied_app(guard, el) && !is_status_icon(el, icon_band) {
                return Some(SensitiveSurfaceLeak {
                    code: "sensitive_notification_shade",
                    reason: "a visible element belongs to a sensitive app",
                });
            }
            if !shade_open && !notification_shade_open(m) {
                continue;
            }
            let has_sensitive_text = ["label", "value"]
                .iter()
                .filter_map(|k| m.get(*k).and_then(Value::as_str))
                .any(contains_sensitive_notification_text);
            if has_sensitive_text {
                return Some(SensitiveSurfaceLeak {
                    code: "sensitive_notification_shade",
                    reason: "notification shade displays authentication or sensitive code text",
                });
            }
        }
    }

    None
}

#[cfg(test)]
#[path = "surface_leak_tests.rs"]
mod tests;
