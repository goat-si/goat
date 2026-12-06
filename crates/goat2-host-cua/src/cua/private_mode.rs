use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub const PRIVATE_MODE_ENV: &str = "GOAT2_CUA_PRIVATE_MODE";
/// Forward-compatible allowlisted driver environment variables for DisplayMaskPolicy.
/// Host-side capture masking (`evaluate_capture_privacy`, `scrub_secure_elements_in_tree`,
/// `extract_secure_redact_rects`) enforces privacy regardless of whether the pinned driver
/// binary reads these env vars.
pub const DRIVER_ALLOWED_PIDS_ENV: &str = "CUA_DRIVER_ALLOWED_PIDS";
pub const DRIVER_EXCLUDED_BUNDLES_ENV: &str = "CUA_DRIVER_EXCLUDED_BUNDLES";
/// Re-exported from `manifest::EXCLUDED_BUNDLE_IDS` (SSOT across manifest, display mask policy,
/// and the macOS Swift helper).
pub const DEFAULT_EXCLUDED_MASK_BUNDLES: &[&str] = super::manifest::EXCLUDED_BUNDLE_IDS;

pub fn parse_private_mode_flag(raw: Option<&str>) -> bool {
    !matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off" | "no")
    )
}
pub fn is_private_mode_enabled_from_env() -> bool {
    parse_private_mode_flag(std::env::var(PRIVATE_MODE_ENV).ok().as_deref())
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RedactRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl RedactRect {
    pub fn is_empty(&self) -> bool {
        !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
    }
    pub fn normalize(self) -> Self {
        let (x, width) = if self.width < 0.0 {
            (self.x + self.width, -self.width)
        } else {
            (self.x, self.width)
        };
        let (y, height) = if self.height < 0.0 {
            (self.y + self.height, -self.height)
        } else {
            (self.y, self.height)
        };
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn clamp_to(self, max_width: f64, max_height: f64) -> Option<Self> {
        if self.is_empty()
            || !max_width.is_finite()
            || !max_height.is_finite()
            || max_width <= 0.0
            || max_height <= 0.0
        {
            return None;
        }
        let x = self.x.max(0.0);
        let y = self.y.max(0.0);
        let right = (self.x + self.width).min(max_width);
        let bottom = (self.y + self.height).min(max_height);
        let rect = Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        };
        (!rect.is_empty()).then_some(rect)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayMaskPolicy {
    pub allowed_pids: Vec<u32>,
    pub excluded_bundle_ids: Vec<String>,
    pub redact_rects: Vec<RedactRect>,
    pub private_mode_enabled: bool,
}
fn normalize_bundle(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    (!value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
    .then_some(value)
}
impl DisplayMaskPolicy {
    pub fn default_security(private_mode_enabled: bool) -> Self {
        Self {
            allowed_pids: vec![],
            excluded_bundle_ids: super::manifest::excluded_bundle_ids()
                .iter()
                .map(|s| (*s).into())
                .collect(),
            redact_rects: vec![],
            private_mode_enabled,
        }
    }
    pub fn with_allowed_pids(mut self, pids: impl IntoIterator<Item = u32>) -> Self {
        self.allowed_pids = pids.into_iter().filter(|p| *p > 0).collect();
        self
    }
    pub fn with_excluded_bundles(mut self, bundles: impl IntoIterator<Item = String>) -> Self {
        self.excluded_bundle_ids.extend(bundles);
        self
    }
    pub fn with_redact_rects(mut self, rects: Vec<RedactRect>) -> Self {
        self.redact_rects = rects;
        self
    }
    pub fn should_mask_window(&self, pid: u64, bundle_id: Option<&str>) -> bool {
        let excluded_by_manifest = bundle_id.is_some_and(super::manifest::is_excluded_application);
        let bundle = bundle_id.and_then(normalize_bundle);
        excluded_by_manifest
            || bundle.as_ref().is_some_and(|b| {
                super::manifest::excluded_bundle_ids().contains(&b.as_str())
                    || self
                        .excluded_bundle_ids
                        .iter()
                        .filter_map(|v| normalize_bundle(v))
                        .any(|v| v == *b)
            })
            || (!self.allowed_pids.is_empty()
                && !self.allowed_pids.iter().any(|p| u64::from(*p) == pid))
    }
    pub fn to_driver_env(&self) -> Vec<(String, String)> {
        let pids = self
            .allowed_pids
            .iter()
            .copied()
            .filter(|p| *p > 0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let bundles = self
            .excluded_bundle_ids
            .iter()
            .filter_map(|v| normalize_bundle(v))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(",");
        let mut entries = Vec::new();
        if !pids.is_empty() {
            entries.push((DRIVER_ALLOWED_PIDS_ENV.into(), pids));
        }
        entries.push((DRIVER_EXCLUDED_BUNDLES_ENV.into(), bundles));
        entries
    }
    pub fn to_watch_params(&self, watch_id: &str) -> Value {
        json!({"watchId": watch_id, "privateMode": self.private_mode_enabled, "allowedPids": self.allowed_pids, "excludedBundleIds": self.excluded_bundle_ids, "redactRects": self.redact_rects})
    }
}
pub fn is_private_browsing_title(title: &str, _bundle_id: Option<&str>) -> bool {
    let title = title.trim().to_lowercase();
    [
        "private browsing",
        "incognito",
        "inprivate",
        "private",
        "[private browsing]",
    ]
    .contains(&title.as_str())
        || [
            " — private browsing",
            " - private browsing",
            " (incognito)",
            " - incognito",
            " - inprivate",
            " [inprivate]",
            " — private",
            " [private browsing]",
        ]
        .iter()
        .any(|s| title.ends_with(s))
}
#[derive(Debug, PartialEq, Eq)]
pub enum CapturePrivacyVerdict {
    Allowed,
    Refused {
        code: &'static str,
        reason: &'static str,
    },
}
pub fn evaluate_capture_privacy(
    policy: &DisplayMaskPolicy,
    pid: u64,
    bundle_id: Option<&str>,
    window_title: Option<&str>,
    secure_input_active: bool,
) -> CapturePrivacyVerdict {
    if policy.should_mask_window(pid, bundle_id) {
        return CapturePrivacyVerdict::Refused {
            code: "appNotApproved",
            reason: "window is excluded by display mask policy",
        };
    }
    if secure_input_active {
        return CapturePrivacyVerdict::Refused {
            code: "privateMode",
            reason: "secure input active",
        };
    }
    if policy.private_mode_enabled
        && window_title.is_some_and(|title| is_private_browsing_title(title, bundle_id))
    {
        return CapturePrivacyVerdict::Refused {
            code: "privateMode",
            reason: "private browsing window",
        };
    }
    CapturePrivacyVerdict::Allowed
}
fn secure(element: &Map<String, Value>) -> bool {
    ["role", "subrole"]
        .iter()
        .any(|key| element.get(*key).and_then(Value::as_str) == Some("AXSecureTextField"))
}
pub fn extract_secure_redact_rects(state: &Map<String, Value>) -> Vec<RedactRect> {
    state
        .get("elements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let element = v.as_object()?;
            if !secure(element) {
                return None;
            }
            let b = element
                .get("frame")
                .or_else(|| element.get("bounds"))?
                .as_object()?;
            let num = |key: &str| b.get(key).and_then(Value::as_f64);
            let r = RedactRect {
                x: num("x")?,
                y: num("y")?,
                width: num("width").or_else(|| num("w"))?,
                height: num("height").or_else(|| num("h"))?,
            };
            (!r.is_empty()).then_some(r)
        })
        .collect()
}
pub fn scrub_secure_elements_in_tree(state: &mut Map<String, Value>) -> usize {
    let Some(elements) = state.get_mut("elements").and_then(Value::as_array_mut) else {
        return 0;
    };
    let mut count = 0;
    for element in elements.iter_mut().filter_map(Value::as_object_mut) {
        if !secure(element) {
            continue;
        }
        let mut changed = false;
        for key in ["value", "value_state"] {
            if let Some(value) = element.get_mut(key)
                && !value.is_null()
                && value.as_str() != Some("")
                && value.as_str() != Some("[redacted]")
            {
                *value = Value::String("[redacted]".into());
                changed = true;
            }
        }
        count += usize::from(changed);
    }
    count
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flags_and_titles() {
        for s in [
            None,
            Some(""),
            Some("1"),
            Some("TRUE"),
            Some(" on "),
            Some("yes"),
            Some("other"),
        ] {
            assert!(parse_private_mode_flag(s), "expected true for {s:?}");
        }
        for s in ["0", " FALSE ", "off", "No", "  no  "] {
            assert!(
                !parse_private_mode_flag(Some(s)),
                "expected false for {s:?}"
            );
        }
        for t in [
            "Site — Private Browsing",
            "site (Incognito)",
            "Site - InPrivate",
            "[Private Browsing]",
        ] {
            assert!(is_private_browsing_title(t, None));
        }
        for t in ["Private Notes.txt", "Incognito Design Doc"] {
            assert!(!is_private_browsing_title(t, None));
        }
    }
    #[test]
    fn rectangles_and_policy() {
        let r = RedactRect {
            x: -2.0,
            y: 1.0,
            width: 5.0,
            height: 4.0,
        };
        assert_eq!(
            r.clamp_to(10.0, 3.0),
            Some(RedactRect {
                x: 0.0,
                y: 1.0,
                width: 3.0,
                height: 2.0
            })
        );
        let p = DisplayMaskPolicy::default_security(true)
            .with_allowed_pids([4, 2, 4, 0])
            .with_excluded_bundles([" X.Vault ".into(), "bad,entry".into()]);
        assert!(p.should_mask_window(4, Some("COM.APPLE.PASSWORDS")));
        assert!(p.should_mask_window(3, None));
        assert!(!p.should_mask_window(4, None));
        assert_eq!(p.to_driver_env()[0].1, "2,4");
        assert!(!p.to_driver_env()[1].1.contains("bad,entry"));
        assert!(matches!(
            evaluate_capture_privacy(&p, 4, None, Some("X - Incognito"), false),
            CapturePrivacyVerdict::Refused { .. }
        ));
        let disabled = DisplayMaskPolicy::default_security(false).with_allowed_pids([4]);
        assert!(matches!(
            evaluate_capture_privacy(&disabled, 4, None, Some("Normal"), true),
            CapturePrivacyVerdict::Refused {
                code: "privateMode",
                ..
            }
        ));
        assert_eq!(
            evaluate_capture_privacy(&disabled, 4, None, Some("X - Incognito"), false),
            CapturePrivacyVerdict::Allowed
        );
        assert_eq!(p.to_watch_params("w")["watchId"], "w");
    }
    #[test]
    fn secure_tree() {
        let mut state = json!({"elements":[{"role":"AXSecureTextField","value":"secret","value_state":"secret","frame":{"x":2,"y":3,"w":10,"h":4}}, {"role":"AXTextField","value":"visible"}]}).as_object().unwrap().clone();
        assert_eq!(extract_secure_redact_rects(&state).len(), 1);
        assert_eq!(scrub_secure_elements_in_tree(&mut state), 1);
        assert_eq!(state["elements"][0]["value"], "[redacted]");
        assert_eq!(state["elements"][1]["value"], "visible");
    }

    #[test]
    fn excluded_bundles_synced_with_manifest_and_cross_platform_sensitive_apps() {
        assert_eq!(
            DEFAULT_EXCLUDED_MASK_BUNDLES,
            super::super::manifest::excluded_bundle_ids()
        );
        let policy = DisplayMaskPolicy::default_security(false).with_allowed_pids([42]);
        for id in super::super::manifest::excluded_bundle_ids() {
            assert!(
                policy.should_mask_window(42, Some(id)),
                "DisplayMaskPolicy must mask manifest excluded bundle {id}"
            );
        }
        for sensitive in [
            "com.apple.tccd",
            "com.apple.coreauthd",
            "com.apple.systempreferences",
            "com.lastpass.lastpass",
            "si.goat.desktop.computer-use",
            r"C:\Windows\regedit.exe",
            r"C:\Windows\SystemApps\SecHealthUI.exe",
            "Windows Security",
            "/usr/libexec/gcr-prompter",
            "/usr/bin/gnome-keyring-daemon",
            "polkit",
        ] {
            assert!(
                policy.should_mask_window(42, Some(sensitive)),
                "DisplayMaskPolicy must mask sensitive app {sensitive}"
            );
        }
        assert!(!policy.should_mask_window(42, Some("com.apple.Notes")));
    }
}
