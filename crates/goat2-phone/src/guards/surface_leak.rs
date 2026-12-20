//! Multi-window, split-screen, Recents preview, and SystemUI notification shade leak guards
//! complementing the primary foreground bundle denylist.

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
    // A zero area cannot hide a positive box or another positive area alias.
    // Missing geometry still means potentially visible.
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

fn entry_bundle_id(entry: &Value) -> Option<&str> {
    if let Some(s) = entry.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then_some(trimmed);
    }
    let obj = entry.as_object()?;
    str_field(
        obj,
        &[
            "bundleId",
            "bundle_id",
            "packageName",
            "package_name",
            "package",
            "appId",
            "app_id",
        ],
    )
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

// A bundle can own a status glyph without exposing its window. Size alone would
// also exempt small previews. Require a chrome role and a complete top-band box.
fn is_status_icon(entry: &Value, protected_context: bool) -> bool {
    let Some(obj) = entry.as_object() else {
        return false;
    };
    let chrome_role = |role: &str| {
        matches!(
            role,
            "status_bar_icon" | "status_bar" | "system_icon" | "icon"
        )
    };
    // A marker may corroborate chrome, but cannot override context or a conflicting role.
    if protected_context
        || is_recents_or_switcher_context(obj)
        || is_lockscreen_or_shade_context(obj)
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
    boxes.peek().is_some() && boxes.all(|bounds| valid_icon_box(obj, bounds))
}

fn valid_icon_box(obj: &serde_json::Map<String, Value>, bounds: &Value) -> bool {
    const BAND: f64 = 48.0;
    let [Some(x), Some(y), Some(w), Some(h)] =
        ["x", "y", "width", "height"].map(|key| bounds.get(key).and_then(Value::as_f64))
    else {
        return false;
    };
    x >= 0.0
        && y >= 0.0
        && w > 0.0
        && w <= BAND
        && h > 0.0
        && y + h <= BAND
        && AREA_KEYS
            .iter()
            .filter_map(|key| obj.get(*key))
            .all(|value| {
                value.as_f64().is_some_and(|area| {
                    area.is_finite() && area > 0.0 && area <= BAND * BAND && area <= w * h + 1.0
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
    bool_field(
        obj,
        &[
            "locked",
            "isLocked",
            "is_locked",
            "keyguard",
            "keyguardActive",
            "keyguard_active",
        ],
    ) || surface_contains(
        obj,
        &["lockscreen", "lock_screen", "coversheet", "keyguard"],
    ) || notification_shade_open(obj)
}

fn notification_shade_open(obj: &serde_json::Map<String, Value>) -> bool {
    bool_field(
        obj,
        &[
            "notificationShadeOpen",
            "notification_shade_open",
            "notificationCenterOpen",
            "notification_center_open",
            "shadeExpanded",
            "shade_expanded",
            "notificationCenterActive",
            "notification_center_active",
        ],
    ) || surface_contains(obj, &["shade", "notification"])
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
];

const SURFACE_STRING_KEYS: &[&str] = &["surface", "systemSurface", "system_surface"];

fn has_malformed_surface_field(obj: &serde_json::Map<String, Value>) -> bool {
    for key in SURFACE_BOOL_KEYS {
        if let Some(val) = obj.get(*key)
            && !val.is_boolean()
        {
            return true;
        }
    }
    for key in SURFACE_ARRAY_KEYS {
        if let Some(val) = obj.get(*key)
            && !val.is_array()
        {
            return true;
        }
    }
    for key in SURFACE_STRING_KEYS {
        if let Some(val) = obj.get(*key)
            && !val.is_string()
        {
            return true;
        }
    }
    if let (Some(Value::Bool(camel)), Some(Value::Bool(snake))) =
        (obj.get("surfaceAttested"), obj.get("surface_attested"))
        && camel != snake
    {
        return true;
    }
    false
}

fn has_explicit_false_surface_attestation(obj: &serde_json::Map<String, Value>) -> bool {
    ["surfaceAttested", "surface_attested"]
        .iter()
        .any(|k| matches!(obj.get(*k), Some(Value::Bool(false))))
}

/// Returns `true` when an observation or foreground-probe payload explicitly carries typed
/// multi-surface attestation (`surfaceAttested: true`, or typed `visibleWindows`/`windows` array,
/// `recentsActive`/`recentsVisible` bool, `notificationShadeOpen` bool, and
/// `secureOverlayDetected`/`secureOverlay` bool), failing closed on `null`, wrong JSON types,
/// or conflicting/explicit `false` attestation keys.
pub fn detail_has_attested_surface_metadata(detail: &Value) -> bool {
    let Some(obj) = detail.as_object() else {
        return false;
    };
    if has_malformed_surface_field(obj) || has_explicit_false_surface_attestation(obj) {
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

/// Inspects an observation `detail` object for secondary sensitive-surface leaks:
/// - explicitly-negative (`surfaceAttested: false`) or malformed (`null` / wrong JSON type)
///   surface metadata fields fail closed with `surface_metadata_invalid`
/// - split-screen / multi-window / PiP / Recents preview cards showing a sensitive or secure app
/// - SystemUI notification shade / secure overlay exposing sensitive app metadata or OTP/2FA text
pub fn detect_sensitive_surface_leak(
    guard: &DenylistPolicyGuard,
    detail: &Value,
) -> Option<SensitiveSurfaceLeak> {
    detect_sensitive_surface_leak_inner(guard, detail, true)
}

/// Same fail-closed checks as [`detect_sensitive_surface_leak`] (including malformed surface
/// fields, conflicting `surfaceAttested` / `surface_attested` aliases, secure overlays, Recents
/// previews, split-screen sensitive windows, and notification shade leaks), omitting only the
/// plain `surfaceAttested: false` rejection so wait/observe retry paths and lightweight
/// `probe_foreground` calls (before falling back to full attested `observe_background`) can
/// distinguish an unattested probe or mid-transition scan from a real leak or malformed payload.
pub(crate) fn detect_sensitive_surface_leak_excluding_unattested(
    guard: &DenylistPolicyGuard,
    detail: &Value,
) -> Option<SensitiveSurfaceLeak> {
    detect_sensitive_surface_leak_inner(guard, detail, false)
}

fn detect_sensitive_surface_leak_inner(
    guard: &DenylistPolicyGuard,
    detail: &Value,
    reject_explicit_false_attestation: bool,
) -> Option<SensitiveSurfaceLeak> {
    let obj = detail.as_object()?;
    if has_malformed_surface_field(obj) {
        return Some(SensitiveSurfaceLeak {
            code: "surface_metadata_invalid",
            reason: "surface metadata field had a null or unexpected JSON type",
        });
    }
    if reject_explicit_false_attestation && has_explicit_false_surface_attestation(obj) {
        return Some(SensitiveSurfaceLeak {
            code: "surface_metadata_invalid",
            reason: "surface metadata was explicitly reported as unattested",
        });
    }
    let fg = str_field(obj, &["foregroundBundle", "foreground_bundle"]);

    // 1. Explicit secure overlay flag.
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

    // 2. Recents / App Switcher preview cards.
    let in_overview = is_recents_or_switcher_context(obj) || is_launcher_bundle(fg);
    for key in ["recentApps", "recent_apps", "recents", "cards"] {
        if let Some(items) = obj.get(key).and_then(Value::as_array) {
            for item in items {
                if !has_positive_visible_area(item) {
                    continue;
                }
                let denied_bundle = entry_bundle_id(item).is_some_and(|b| guard.is_denied(b));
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
    let protected_context = in_overview || locked_or_shaded;
    // 3. Multi-window / split-screen / PiP visible windows.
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
                let denied_bundle = entry_bundle_id(item).is_some_and(|b| guard.is_denied(b));
                if denied_bundle || entry_is_secure(item) {
                    if in_overview {
                        return Some(SensitiveSurfaceLeak {
                            code: "recents_sensitive_preview",
                            reason: "a sensitive app card is visible in Recents or launcher overview",
                        });
                    }
                    if is_status_icon(item, protected_context) {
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

    // 4. SystemUI notification shade / notification center leak guard.
    for key in [
        "notifications",
        "activeNotifications",
        "active_notifications",
        "overlayBundles",
        "overlay_bundles",
    ] {
        if let Some(items) = obj.get(key).and_then(Value::as_array) {
            for item in items {
                let denied_bundle = entry_bundle_id(item).is_some_and(|b| guard.is_denied(b));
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
                if (denied_bundle && !is_status_icon(item, protected_context))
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

    // A lock screen can legitimately contain a passcode prompt. Only interpret AX
    // text as notification content in a shade, but check denied bundles everywhere.
    let shade_open = notification_shade_open(obj) || is_system_ui_bundle(fg);
    if let Some(elements) = obj.get("elements").and_then(Value::as_array) {
        for el in elements {
            let Some(m) = el.as_object() else {
                continue;
            };
            if entry_bundle_id(el).is_some_and(|b| guard.is_denied(b))
                && !is_status_icon(el, protected_context)
            {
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
