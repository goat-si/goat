//! `phone.assert`: whether one read of the screen meets a set of conditions.
//!
//! A read is judged only when it says outright that the phone is unlocked, uncurtained and shows no
//! secure screen. Secure elements never match, a password screen answers no question about its text,
//! and a failure names the condition, never what was on the screen.

use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

const MAX_TEXT_CHARS: usize = 256;

/// Conditions that must all hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenAssertion {
    /// Shown in some element's label or value.
    pub text: Option<String>,
    /// Shown in no element.
    pub gone: Option<String>,
    /// An element with exactly this label exists; `role`, `value` and `enabled` narrow it.
    pub label: Option<String>,
    pub role: Option<String>,
    pub value: Option<String>,
    pub enabled: Option<bool>,
    pub foreground_bundle: Option<String>,
    /// Only whether the screen may be kept as a picture. See [Self::may_be_kept].
    kept: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssertVerdict {
    Passed,
    /// The condition that does not hold.
    Failed(&'static str),
    /// The read cannot answer; the refusal code says why.
    Refused(String),
}

fn refused(code: &str) -> AssertVerdict {
    AssertVerdict::Refused(code.to_owned())
}

fn fold(text: &str) -> String {
    text.trim().nfc().collect::<String>().to_lowercase()
}

impl ScreenAssertion {
    /// Reads the `phone.assert` argument.
    pub fn parse(spec: &Value) -> Result<Self, &'static str> {
        const KEYS: [&str; 7] = [
            "text",
            "gone",
            "label",
            "role",
            "value",
            "enabled",
            "foregroundBundle",
        ];
        let Some(obj) = spec.as_object() else {
            return Err("phone.assert requires an object of conditions.");
        };
        if obj.keys().any(|key| !KEYS.contains(&key.as_str())) {
            return Err("Unknown condition passed to phone.assert.");
        }
        let text = |key: &str, may_be_empty: bool| match obj.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s))
                if s.chars().count() <= MAX_TEXT_CHARS
                    && (may_be_empty || !s.trim().is_empty()) =>
            {
                Ok(Some(s.trim().to_owned()))
            }
            Some(_) => Err("phone.assert text conditions must be strings of 1 to 256 characters."),
        };
        let enabled = match obj.get("enabled") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(flag)) => Some(*flag),
            Some(_) => return Err("phone.assert enabled must be a boolean."),
        };
        let parsed = Self {
            text: text("text", false)?,
            gone: text("gone", false)?,
            label: text("label", false)?,
            role: text("role", false)?,
            value: text("value", true)?,
            enabled,
            foreground_bundle: text("foregroundBundle", false)?,
            kept: false,
        };
        if parsed.label.is_none()
            && (parsed.role.is_some() || parsed.value.is_some() || parsed.enabled.is_some())
        {
            return Err("phone.assert role, value and enabled need the element's label.");
        }
        if parsed == Self::default() {
            return Err("phone.assert needs at least one condition.");
        }
        Ok(parsed)
    }

    /// Passes on every screen a screenshot is allowed of: unlocked, and without a password field. A
    /// game or a video has no elements at all, which is no reason to refuse. A read that failed is.
    pub fn may_be_kept() -> Self {
        Self {
            kept: true,
            ..Self::default()
        }
    }

    fn reads_elements(&self) -> bool {
        self.kept || self.text.is_some() || self.gone.is_some() || self.label.is_some()
    }

    /// Judges one observation payload.
    pub fn judge(&self, detail: &Value) -> AssertVerdict {
        for (key, code) in [
            ("locked", "device_locked"),
            ("secureScreenDetected", "secure_screen_detected"),
            ("privacyCurtainActive", "privacy_curtain_active"),
        ] {
            match detail.get(key) {
                Some(Value::Bool(false)) => {}
                Some(Value::Bool(true)) => return refused(code),
                _ => return refused("screen_not_readable"),
            }
        }
        if let Some(wanted) = &self.foreground_bundle
            && !detail
                .get("foregroundBundle")
                .and_then(Value::as_str)
                .is_some_and(|app| app.trim().eq_ignore_ascii_case(wanted))
        {
            return AssertVerdict::Failed("foreground_bundle");
        }
        if !self.reads_elements() {
            return AssertVerdict::Passed;
        }
        let Some(elements) = detail.get("elements").and_then(Value::as_array) else {
            return refused("screen_not_readable");
        };
        if detail.get("elementsMalformed").and_then(Value::as_bool) == Some(true) {
            return refused("screen_not_readable");
        }
        if is_password_screen(detail, elements) {
            return refused("secure_element_blocked");
        }
        if self.kept && tree_failed(detail) {
            return refused("screen_not_readable");
        }
        let shown: Vec<&Value> = elements.iter().filter(|el| is_shown(el)).collect();
        if let Some(wanted) = &self.text
            && !shown.iter().any(|el| shows(el, &fold(wanted)))
        {
            return AssertVerdict::Failed("text");
        }
        if let Some(unwanted) = &self.gone {
            if shown.iter().any(|el| shows(el, &fold(unwanted))) {
                return AssertVerdict::Failed("gone");
            }
            if elements.is_empty() || is_truncated(detail) {
                return refused("screen_not_readable");
            }
        }
        self.judge_element(&shown)
    }

    fn judge_element(&self, shown: &[&Value]) -> AssertVerdict {
        let Some(label) = self.label.as_deref().map(fold) else {
            return AssertVerdict::Passed;
        };
        let mut left: Vec<&&Value> = shown
            .iter()
            .filter(|el| field(el, "label").is_some_and(|text| fold(text) == label))
            .collect();
        if left.is_empty() {
            return AssertVerdict::Failed("label");
        }
        if let Some(role) = &self.role {
            left.retain(|el| field(el, "role").is_some_and(|r| r.eq_ignore_ascii_case(role)));
            if left.is_empty() {
                return AssertVerdict::Failed("role");
            }
        }
        if let Some(value) = &self.value {
            left.retain(|el| fold(field(el, "value").unwrap_or_default()) == fold(value));
            if left.is_empty() {
                return AssertVerdict::Failed("value");
            }
        }
        if let Some(enabled) = self.enabled {
            left.retain(|el| el.get("enabled") == Some(&Value::Bool(enabled)));
            if left.is_empty() {
                return AssertVerdict::Failed("enabled");
            }
        }
        AssertVerdict::Passed
    }
}

fn field<'a>(element: &'a Value, key: &str) -> Option<&'a str> {
    element.get(key).and_then(Value::as_str)
}

fn is_shown(element: &Value) -> bool {
    element.get("onScreen") != Some(&Value::Bool(false))
}

fn shows(element: &Value, wanted: &str) -> bool {
    ["label", "text", "value"]
        .iter()
        .filter_map(|key| field(element, key))
        .any(|text| fold(text).contains(wanted))
}

/// A flag of any other type than `false` counts as raised.
fn raised(value: Option<&Value>) -> bool {
    !matches!(value, None | Some(Value::Null | Value::Bool(false)))
}

fn is_password_screen(detail: &Value, elements: &[Value]) -> bool {
    raised(detail.get("hasPasswordField"))
        || match detail.get("maskedRegions") {
            None | Some(Value::Null) => false,
            Some(Value::Array(regions)) => !regions.is_empty(),
            Some(_) => true,
        }
        || elements
            .iter()
            .any(|el| raised(el.get("isSecure")) || raised(el.get("is_secure")))
}

fn is_truncated(detail: &Value) -> bool {
    raised(detail.get("elementsTruncated")) || tree_failed(detail)
}

/// The phone could not list its elements, or not all of them in time.
fn tree_failed(detail: &Value) -> bool {
    raised(detail.get("axTreeFailure"))
        || match detail.get("banners") {
            None | Some(Value::Null) => false,
            Some(Value::Array(banners)) => banners.iter().any(|banner| {
                banner
                    .as_str()
                    .is_none_or(|b| b.starts_with("ax_tree") || b == "ax_timeout")
            }),
            Some(_) => true,
        }
}

#[cfg(test)]
#[path = "assertion_tests.rs"]
mod tests;
