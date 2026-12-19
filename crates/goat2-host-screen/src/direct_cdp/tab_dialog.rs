//! JavaScript dialog state and sanitized/redacted dialog location helpers split from `tab.rs`.

use serde_json::{Value, json};

/// A pending JavaScript dialog (its message already redacted).
#[derive(Clone, Debug)]
pub(crate) struct PendingDialog {
    pub(crate) seq: u64,
    pub(crate) kind: String,
    pub(crate) message: String,
    /// Normalized `http`/`https` origin of the frame that opened the dialog (omitted if unparseable).
    pub(crate) origin: Option<String>,
    /// Sanitized `http`/`https` frame URL with credentials, query, and fragment stripped.
    pub(crate) url: Option<String>,
}

/// Parses a JS dialog frame URL, allowing only `http`/`https` URLs with a non-opaque origin,
/// stripping credentials, query string, and fragment. Unparseable or non-HTTP(S) inputs return
/// `(None, None)` so raw unparsed strings and query secrets are never exposed.
pub(crate) fn sanitize_dialog_location(raw: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return (None, None);
    };
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return (None, None);
    }
    let origin = parsed.origin().ascii_serialization();
    if origin.is_empty() || origin == "null" {
        return (None, None);
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    (Some(origin), Some(parsed.into()))
}

/// Redacts a sanitized dialog location value against static secret patterns (including Luhn card
/// numbers and password bullets) and known dynamic/cookie secrets (case-insensitive percent
/// encoding, longest-first matching, blank-secret skipping), then clamps to `max_chars`.
/// When `is_origin` is true, preserves exact WHATWG origin serialization without appending a path `/`.
pub(crate) fn redact_dialog_location_field(
    raw: &str,
    secrets: &[String],
    max_chars: usize,
    is_origin: bool,
) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut s = if is_origin {
        if super::super::redact::contains_luhn_card_number(raw) {
            crate::secrets::redact::replacement().to_owned()
        } else {
            super::super::redact::mask_password_bullets(&crate::secrets::redact::redact_text(raw))
        }
    } else {
        super::super::redact::redact_observed_text(raw)
    };
    let snapshot = super::super::dynamic_secrets::DynamicSecrets {
        cookies: Vec::new(),
        sensitive_values: secrets.to_vec(),
    };
    if let Some(redactor) = super::super::dynamic_secrets::DynamicSecretRedactor::new(&snapshot) {
        s = redactor.redact_text(&s);
    }
    let mut chars = s.chars();
    let out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{out}…[truncated]")
    } else {
        out
    }
}

/// Additively attaches sanitized, redacted `origin` and `url` fields onto `observation["dialog"]`.
pub(crate) fn attach_dialog_location(
    map: &mut serde_json::Map<String, Value>,
    dialog: &PendingDialog,
    secrets: &[String],
    include_url: bool,
    max_url_chars: usize,
) {
    let Some(Value::Object(dlg)) = map.get_mut("dialog") else {
        return;
    };
    if let Some(origin) = dialog.origin.as_deref() {
        let masked = redact_dialog_location_field(origin, secrets, max_url_chars, true);
        if !masked.is_empty() {
            dlg.insert("origin".into(), json!(masked));
        }
    }
    if include_url && let Some(url) = dialog.url.as_deref() {
        let masked = redact_dialog_location_field(url, secrets, max_url_chars, false);
        if !masked.is_empty() {
            dlg.insert("url".into(), json!(masked));
        }
    }
}
