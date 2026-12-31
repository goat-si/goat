use serde_json::Value;
use std::collections::HashMap;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// A list of secret values that is cleared when dropped (no Debug: it would print them).
pub(crate) struct SecretValues(Vec<String>);
impl Drop for SecretValues {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
impl ZeroizeOnDrop for SecretValues {}
impl std::ops::Deref for SecretValues {
    type Target = [String];
    fn deref(&self) -> &[String] {
        &self.0
    }
}
/// Secret values one page holds now (no Debug: it would print them).
#[derive(Clone, Default)]
pub(crate) struct DynamicSecrets {
    pub cookies: Vec<(String, String)>,
    pub sensitive_values: Vec<String>,
}
impl Drop for DynamicSecrets {
    fn drop(&mut self) {
        self.cookies.zeroize();
        self.sensitive_values.zeroize();
    }
}
impl ZeroizeOnDrop for DynamicSecrets {}
impl DynamicSecrets {
    /// Every value that counts as a secret: the sensitive field values and the cookie values the
    /// cookie rule ([cookie_boundary]) does not spare.
    pub(crate) fn secret_values(&self) -> SecretValues {
        let cookies = self
            .cookies
            .iter()
            .filter(|(name, value)| cookie_boundary(name, value).is_some())
            .map(|(_, value)| value.clone());
        let values = self.sensitive_values.iter().cloned();
        SecretValues(values.chain(cookies).collect())
    }

    #[cfg(test)]
    pub(crate) fn of_values(values: &[&str]) -> Self {
        Self {
            cookies: Vec::new(),
            sensitive_values: values.iter().map(|v| (*v).to_owned()).collect(),
        }
    }

    #[cfg(test)]
    pub(crate) fn of_cookies(cookies: &[(&str, &str)]) -> Self {
        Self {
            cookies: cookies
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            sensitive_values: Vec::new(),
        }
    }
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
        "jwt",
    ]
    .iter()
    .any(|v| s.contains(v))
        || ["auth", "pin"].contains(&s.as_str())
        || s.ends_with("_pin")
        || s.ends_with("-pin")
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
/// Whether a value looks like a credential whatever its cookie is called: a run of 12 or more token
/// characters with both letters and digits, or a value the static secret rules mask.
fn opaque(value: &str) -> bool {
    value
        .split(|c: char| !(c.is_ascii_alphanumeric() || "+/=_-".contains(c)))
        .any(|run| {
            run.len() >= 12
                && run.bytes().any(|b| b.is_ascii_digit())
                && run.bytes().any(|b| b.is_ascii_alphabetic())
        })
        || goat2_host_secrets::redact::redact_text(value) != value
}
/// Whether a cookie value is a secret, and then whether it only matches as a whole word. None for
/// low-entropy values, short values of ordinary cookies and preference cookies (theme, locale), whose
/// values are everyday words; a preference cookie holding an opaque value is still a secret.
fn cookie_boundary(name: &str, value: &str) -> Option<bool> {
    let trimmed = value.trim();
    if low(trimmed) {
        return None;
    }
    let spared =
        !secret_name(name) && (trimmed.len() < 6 || (preference(name) && !opaque(trimmed)));
    (!spared).then_some(trimmed.len() < 6)
}
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
/// Whether text[start..end] stands as a word of its own. Korean, Japanese and Chinese attach particles
/// straight to a value, so a letter outside ASCII never continues an ASCII one.
pub(crate) fn word_boundaries(text: &str, start: usize, end: usize) -> bool {
    let continues = |neighbor: Option<char>, edge: Option<char>| {
        neighbor.is_some_and(|c| word(c) && (c.is_ascii() || !edge.is_some_and(|e| e.is_ascii())))
    };
    let value = &text[start..end];
    !continues(text[..start].chars().next_back(), value.chars().next())
        && !continues(text[end..].chars().next(), value.chars().next_back())
}
/// The JSON number a value of digits and phone or card punctuation reads as.
fn as_number(value: &str) -> Option<u64> {
    if !value
        .chars()
        .all(|c| c.is_ascii_digit() || c.is_whitespace() || "+().-".contains(c))
    {
        return None;
    }
    let digits: String = value.chars().filter(char::is_ascii_digit).collect();
    digits.parse::<f64>().ok().map(f64::to_bits)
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
type Needles = HashMap<u8, Vec<(String, bool)>>;

/// Searched forms with whether each needs word boundaries, by first byte and longest first.
fn by_first_byte(forms: impl IntoIterator<Item = (String, bool)>) -> Needles {
    let mut needles = Needles::new();
    for (form, bounded) in forms {
        if let Some(&first) = form.as_bytes().first() {
            needles.entry(first).or_default().push((form, bounded));
        }
    }
    for bucket in needles.values_mut() {
        bucket.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    }
    needles
}
/// The length of the longest form that matches at byte pos of text.
fn match_len(needles: &Needles, text: &str, pos: usize) -> Option<usize> {
    needles
        .get(text.as_bytes().get(pos)?)?
        .iter()
        .find(|(s, w)| {
            matches_at(text, pos, s) && (!*w || word_boundaries(text, pos, pos + s.len()))
        })
        .map(|(s, _)| s.len())
}
/// text with every match of needles replaced.
fn hide(needles: &Needles, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        if let Some(len) = match_len(needles, text, i) {
            out.push_str(goat2_host_secrets::redact::replacement());
            i += len;
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}
pub(crate) struct DynamicSecretRedactor {
    /// The searched forms by first byte (a match always starts with that exact byte), longest first.
    needles: Needles,
    raw_secrets: Vec<(String, bool)>,
    /// Sorted.
    numbers: Vec<u64>,
    /// The forms of values with 13 or more digits, which a card rule could cut before they match.
    digit_forms: Needles,
}
impl Drop for DynamicSecretRedactor {
    fn drop(&mut self) {
        self.raw_secrets.zeroize();
        self.numbers.zeroize();
        for needles in [&mut self.needles, &mut self.digit_forms] {
            needles.values_mut().for_each(Zeroize::zeroize);
        }
    }
}
impl ZeroizeOnDrop for DynamicSecretRedactor {}
impl DynamicSecretRedactor {
    pub(crate) fn new(snapshot: &DynamicSecrets) -> Option<Self> {
        Self::build(snapshot, false)
    }
    /// [Self::new] for what is read off the page as a whole (observations, screenshots, prints): every
    /// value of four or more bytes matches anywhere, also inside a longer word or number.
    pub(crate) fn strict(snapshot: &DynamicSecrets) -> Option<Self> {
        Self::build(snapshot, true)
    }
    fn build(snapshot: &DynamicSecrets, strict: bool) -> Option<Self> {
        let bounded = |s: &str| s.len() < 4 || (!strict && short_digits(s));
        let mut needles: HashMap<String, bool> = HashMap::new();
        let mut raw_secrets: Vec<(String, bool)> = Vec::new();
        let mut numbers = Vec::new();
        let mut add = |s: String, w: bool| {
            needles.entry(s).and_modify(|old| *old &= w).or_insert(w);
        };
        for raw in &snapshot.sensitive_values {
            let trimmed = raw.trim();
            // Any non-blank value counts, however short; a blank one would only mask spacing.
            if trimmed.is_empty() {
                continue;
            }
            let short = bounded(trimmed);
            raw_secrets.push((raw.clone(), short));
            for form in forms(raw) {
                if !form.is_empty() {
                    let w = short || bounded(&form);
                    add(form, w);
                }
            }
            numbers.extend(as_number(trimmed));
        }
        for (name, val) in &snapshot.cookies {
            let Some(w) = cookie_boundary(name, val) else {
                continue;
            };
            let w = w && (!strict || val.trim().len() < 4);
            numbers.extend(as_number(val.trim()));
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
        numbers.sort_unstable();
        if needles.is_empty() && numbers.is_empty() {
            return None;
        }
        let digit_forms = raw_secrets
            .iter()
            .filter(|(s, _)| s.bytes().filter(u8::is_ascii_digit).count() >= 13)
            .flat_map(|(s, _)| forms(s))
            .map(|form| (form, false));
        let digit_forms = by_first_byte(digit_forms);
        Some(Self {
            digit_forms,
            needles: by_first_byte(needles),
            raw_secrets,
            numbers,
        })
    }
    /// Hides the known values that hold 13 or more digits, which a card rule could cut before they match.
    pub(crate) fn redact_long_digits(&self, text: &str) -> String {
        hide(&self.digit_forms, text)
    }
    /// The secret values this redactor hides, as the page holds them.
    pub(crate) fn secret_values(&self) -> SecretValues {
        SecretValues(self.raw_secrets.iter().map(|(s, _)| s.clone()).collect())
    }
    /// Whether [Self::redact_text] would hide anything in text.
    pub(crate) fn contains(&self, text: &str) -> bool {
        text.char_indices()
            .any(|(at, _)| match_len(&self.needles, text, at).is_some())
            || super::sensitive_redaction::redact_normalized_secrets_with_flags(
                text,
                &self.raw_secrets,
                "",
            ) != text
    }
    /// Hides the searched forms only: values written with invisible characters or other spacing stay.
    pub(crate) fn redact_forms(&self, text: &str) -> String {
        hide(&self.needles, text)
    }
    pub(crate) fn redact_text(&self, text: &str) -> String {
        let out = self.redact_forms(text);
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
                    .is_some_and(|v| self.numbers.binary_search(&v.to_bits()).is_ok()) =>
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
