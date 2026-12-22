use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Secret values one page holds now (no Debug: it would print them).
#[derive(Clone, Default)]
pub(crate) struct DynamicSecrets {
    pub cookies: Vec<(String, String)>,
    pub sensitive_values: Vec<String>,
}
pub(crate) fn merge(a: &DynamicSecrets, b: &DynamicSecrets) -> DynamicSecrets {
    let mut cookies = Vec::new();
    let mut sensitive_values = Vec::new();
    for s in [a, b] {
        for v in &s.sensitive_values {
            if !v.is_empty() && !sensitive_values.contains(v) {
                sensitive_values.push(v.clone());
            }
        }
        for c in &s.cookies {
            if !c.1.is_empty() && !cookies.contains(c) {
                cookies.push(c.clone());
            }
        }
    }
    DynamicSecrets {
        cookies,
        sensitive_values,
    }
}
fn encode(s: &str, form: bool) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric()
            || if form {
                b"*-._".contains(&b)
            } else {
                b"-_.!~*'()".contains(&b)
            }
        {
            out.push(b as char);
        } else if form && b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
/// Every spelling a value may appear in: raw, percent-encoded, form-encoded and as a JSON string.
pub(crate) fn forms(s: &str) -> Vec<String> {
    let mut out = vec![s.to_string(), encode(s, false), encode(s, true)];
    if let Ok(json) = serde_json::to_string(s)
        && json.len() >= 2
    {
        out.push(json[1..json.len() - 1].to_string());
    }
    out
}
fn short_digits(s: &str) -> bool {
    (3..=6).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}
fn secret_name(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    [
        "token",
        "secret",
        "passw",
        "session",
        "credential",
        "authoriz",
        "csrf",
        "xsrf",
        "otp",
        "cvc",
        "cvv",
    ]
    .iter()
    .any(|v| s.contains(v))
        || s == "auth"
        || s == "sid"
        || s.ends_with(".sid")
        || s.ends_with("_sid")
        || s.ends_with("-sid")
        || s.contains("apikey")
        || s.contains("api-key")
        || s.contains("api_key")
}
fn preference(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    let exact = [
        "theme",
        "lang",
        "language",
        "locale",
        "currency",
        "timezone",
        "tz",
        "region",
        "country",
        "skin",
        "layout",
        "view",
        "sort",
        "consent",
        "gdpr",
        "ccpa",
        "euconsent",
        "sp-cdn",
        "csm-hit",
        "pref",
        "prefs",
        "sidebar",
        "banner",
        "dismissed",
        "_ga",
        "_gid",
        "_gat",
        "_fbp",
    ];
    if exact.contains(&s.as_str()) {
        return true;
    }
    let joined = |left: &str, right: &str| {
        [
            format!("{left}{right}"),
            format!("{left}-{right}"),
            format!("{left}_{right}"),
        ]
        .contains(&s)
    };
    if [
        ("mdn", "theme"),
        ("color", "scheme"),
        ("color", "mode"),
        ("dark", "mode"),
        ("preferred", "locale"),
        ("cookie", "consent"),
        ("optanon", "consent"),
        ("ab", "test"),
        ("ui", "pref"),
        ("ui", "prefs"),
        ("font", "size"),
    ]
    .iter()
    .any(|(a, b)| joined(a, b))
    {
        return true;
    }
    if s == "i18npref"
        || s == "i18nprefs"
        || s == "i18n-pref"
        || s == "i18n-prefs"
        || s == "i18n_pref"
        || s == "i18n_prefs"
    {
        return true;
    }
    if let Some(tail) = s.strip_prefix("lc-") {
        return !tail.is_empty()
            && tail
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    }
    if let Some(tail) = s.strip_prefix("_ga_") {
        return !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_alphanumeric());
    }
    if let Some(tail) = s.strip_prefix("_gcl_") {
        return !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_lowercase());
    }
    false
}
fn low(s: &str) -> bool {
    s.len() < 3
        || ["on", "off", "true", "false", "yes", "no"].contains(&s.to_ascii_lowercase().as_str())
}
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
pub(crate) fn word_boundaries(text: &str, start: usize, end: usize) -> bool {
    !text[..start].chars().next_back().is_some_and(word)
        && !text[end..].chars().next().is_some_and(word)
}
fn matches_at(text: &str, pos: usize, needle: &str) -> bool {
    let Some(part) = text.get(pos..pos + needle.len()) else {
        return false;
    };
    let a = part.as_bytes();
    let b = needle.as_bytes();
    let mut i = 0;
    while i < a.len() {
        if a[i] == b[i] {
            i += 1;
            continue;
        }
        if i >= 1
            && i + 1 < a.len()
            && b[i - 1] == b'%'
            && a[i].eq_ignore_ascii_case(&b[i])
            && a[i + 1].eq_ignore_ascii_case(&b[i + 1])
        {
            i += 2;
            continue;
        }
        if i >= 2 && b[i - 2] == b'%' && a[i].eq_ignore_ascii_case(&b[i]) {
            i += 1;
            continue;
        }
        return false;
    }
    true
}
pub(crate) struct DynamicSecretRedactor {
    needles: Vec<(String, bool)>,
    raw_secrets: Vec<(String, bool)>,
    numbers: HashSet<u64>,
}
impl DynamicSecretRedactor {
    pub(crate) fn new(snapshot: &DynamicSecrets) -> Option<Self> {
        let mut needles: HashMap<String, bool> = HashMap::new();
        let mut raw_secrets: Vec<(String, bool)> = Vec::new();
        let mut numbers = HashSet::new();
        let mut add = |s: String, w: bool| {
            needles.entry(s).and_modify(|old| *old &= w).or_insert(w);
        };
        for raw in &snapshot.sensitive_values {
            let trimmed = raw.trim();
            // Any non-blank value counts, however short; a blank one would only mask spacing.
            if trimmed.is_empty() {
                continue;
            }
            let short = trimmed.len() < 4 || short_digits(trimmed);
            raw_secrets.push((raw.clone(), short));
            for form in forms(raw) {
                if !form.is_empty() {
                    let w = short || form.len() < 4 || short_digits(&form);
                    add(form, w);
                }
            }
            if trimmed
                .chars()
                .all(|c| c.is_ascii_digit() || c.is_whitespace() || "+().-".contains(c))
            {
                let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
                if !digits.is_empty()
                    && let Ok(v) = digits.parse::<f64>()
                {
                    numbers.insert(v.to_bits());
                }
            }
        }
        for (name, val) in &snapshot.cookies {
            let trimmed = val.trim();
            if low(trimmed) {
                continue;
            }
            let secret = secret_name(name);
            if !secret && (preference(name) || trimmed.len() < 6) {
                continue;
            }
            let w = trimmed.len() < 6;
            raw_secrets.push((val.clone(), w));
            for form in forms(val) {
                if form.len() >= 3 {
                    add(form.clone(), w || form.len() < 4);
                    if !name.is_empty() {
                        add(format!("{name}={form}"), false);
                    }
                }
            }
        }
        if needles.is_empty() && numbers.is_empty() {
            return None;
        }
        let mut needles: Vec<_> = needles.into_iter().collect();
        needles.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        Some(Self {
            needles,
            raw_secrets,
            numbers,
        })
    }
    pub(crate) fn redact_text(&self, text: &str) -> String {
        let mut out = String::new();
        let mut i = 0;
        while i < text.len() {
            let mut found = None;
            for (s, w) in &self.needles {
                if matches_at(text, i, s) && (!*w || word_boundaries(text, i, i + s.len())) {
                    found = Some(s.len());
                    break;
                }
            }
            if let Some(len) = found {
                out.push_str(goat2_host_secrets::redact::replacement());
                i += len;
            } else {
                let Some(c) = text[i..].chars().next() else {
                    break;
                };
                out.push(c);
                i += c.len_utf8();
            }
        }
        super::sensitive_redaction::redact_normalized_secrets_with_flags(
            &out,
            &self.raw_secrets,
            goat2_host_secrets::redact::replacement(),
        )
    }
    pub(crate) fn redact_value(&self, value: &mut Value) {
        self.visit(value, 0);
    }
    fn visit(&self, value: &mut Value, depth: usize) {
        if depth > 16 {
            *value = Value::String("[max-depth]".into());
            return;
        }
        match value {
            Value::String(s) => *s = self.redact_text(s),
            Value::Number(n)
                if n.as_f64()
                    .is_some_and(|v| self.numbers.contains(&v.to_bits())) =>
            {
                *value = Value::String(goat2_host_secrets::redact::replacement().into());
            }
            Value::Array(a) => {
                for v in a {
                    self.visit(v, depth + 1);
                }
            }
            Value::Object(map) => {
                let mut old = std::mem::take(map);
                for (k, mut v) in std::mem::take(&mut old) {
                    self.visit(&mut v, depth + 1);
                    let base = self.redact_text(&k);
                    let mut key = base.clone();
                    let mut n = 2;
                    while map.contains_key(&key) {
                        key = format!("{base}#{n}");
                        n += 1;
                    }
                    map.insert(key, v);
                }
            }
            _ => {}
        }
    }
}
#[cfg(test)]
#[path = "dynamic_secrets_tests.rs"]
mod tests;
