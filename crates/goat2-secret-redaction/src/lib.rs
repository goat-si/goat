//! The single secret redaction ruleset, Rust engine (lane P3-V, owner decision 2026-11-29). Its own
//! crate so the host (`goat2-host` `secrets::redact`) and the engine drivers (`goat2-engine-codex`
//! diagnostics) use one engine.
//!
//! The rules are data in `packages/secret-redaction/rules.json`, read here with `include_str!`; the
//! TypeScript engine in that package (which P3-B applies at capture time) reads the same file. Both
//! must pass `packages/secret-redaction/fixtures.json`: [tests] runs it here, vitest runs it there.
//! There is no second ruleset: other redaction in the host (for example the Codex driver's
//! `scrub.rs`) moves onto this one.

use serde::Deserialize;

mod cards;
mod lists;
mod markers;
mod names;
mod network;
mod render;
mod rules;
mod spans;
mod surfaces;

pub use network::{AddressRange, address_range};
pub use surfaces::{
    SENSITIVE_SURFACES_JSON, SensitiveSurfaces, hints_at_sensitive_field, sensitive_surfaces,
};

use rules::{CompiledRule, RULES};
use spans::{for_each_rule_match, redact_snapshot};

/// Pseudonyms for device, network, chat and person ids in text that is exported.
pub mod identifiers;
pub use identifiers::{Pseudonyms, has_identifiers};

/// Exact values handed to running children, redacted by every call below while registered.
pub mod live;
pub use live::{
    LiveSecret, LiveSecretGroup, MIN_LIVE_SECRET_BYTES, StreamingRedactor,
    find_first_live_secret_offset, live_secret_count, max_live_secret_len, redact_live_values,
    register_live_secret, register_live_secret_variants, secret_echo_forms,
};
/// Child `argv` scrubbing before persisting shell traces, audit records, or spill files.
pub mod argv;
pub use argv::{SecretSet, scrub_argv_for_persistence};

/// The ruleset, as committed (workspace-relative path, checked by a test).
pub const RULES_JSON: &str = include_str!("../../../packages/secret-redaction/rules.json");
/// The shared fixtures both engines must pass.
pub const FIXTURES_JSON: &str = include_str!("../../../packages/secret-redaction/fixtures.json");
/// The workspace-relative path of [RULES_JSON].
pub const RULES_PATH: &str = "packages/secret-redaction/rules.json";

/// The attributes of a form field that decide whether its value is a secret.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FieldAttributes {
    #[serde(default)]
    pub r#type: Option<String>,
    #[serde(default)]
    pub autocomplete: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
}

/// Whether a field holds a secret: its value must never be captured, logged or mirrored.
pub fn is_sensitive_field(field: &FieldAttributes) -> bool {
    let rules = &*RULES;
    if let Some(t) = field.r#type.as_deref() {
        let lower = t.to_ascii_lowercase();
        if rules.excluded_field_types.contains(&lower) {
            return false;
        }
        if rules.field_types.contains(&lower) {
            return true;
        }
    }
    let autocomplete = field
        .autocomplete
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    // HTML space separators (the TS engine splits on the same set).
    if autocomplete
        .split(['\t', '\n', '\u{c}', '\r', ' '])
        .any(|token| rules.field_autocomplete.iter().any(|a| a == token))
    {
        return true;
    }
    rules.name_or_id
        && [&field.name, &field.id]
            .into_iter()
            .flatten()
            .any(|value| rules.secret_name.is_match(value.as_bytes()))
}

/// Whether a name (a field, header, JSON key or query parameter) names a credential.
pub fn is_secret_name(name: &str) -> bool {
    RULES.secret_name.is_match(name.as_bytes())
}

/// Whether a JSON key names a credential even when its value is numeric (exempts recognized
/// numeric token counters like `max_tokens`, `input_tokens`, and `output_tokens` while keeping
/// numeric credentials such as `mfa_token`, `access_token`, `otp`, and `cvv` redacted).
pub fn is_numeric_secret_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    RULES.secret_name.is_match(bytes) && !RULES.exempt_numeric_token_name.is_match(bytes)
}

/// Whether a JSON object entry `(key, value)` should be replaced with [replacement].
pub fn is_secret_json_value(key: &str, value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Number(_) => is_numeric_secret_name(key),
        _ => is_secret_name(key),
    }
}

/// Replaces every secret the ruleset recognises in `text` with the replacement marker.
pub fn redact_text(text: &str) -> String {
    redact_with(text, &[], RULES.replacement.as_bytes(), false)
}

/// Like [redact_text], writing `replacement` instead of the default marker.
pub fn redact_text_with_replacement(text: &str, replacement: &str) -> String {
    redact_with(text, &[], replacement.as_bytes(), false)
}

/// The `diagnostic` profile, then [redact_text]'s rules, for diagnostic text a driver hands on (failed-turn
/// and exit reasons, RPC errors, probe messages): credential-named fields in free text, bare hex
/// runs of 32+ characters and short `sk-` keys. Not for logs or snapshots (it removes git SHAs).
pub fn redact_diagnostic(text: &str) -> String {
    // The profile first: its matches are wider (an `sk-` key with a `.` part), so a base rule
    // never cuts a credential short and leaves its tail behind (review r1).
    redact_with(text, &RULES.diagnostic, RULES.replacement.as_bytes(), false)
}

/// Like [redact_diagnostic], writing `replacement` instead of the default marker.
pub fn redact_diagnostic_with_replacement(text: &str, replacement: &str) -> String {
    redact_with(text, &RULES.diagnostic, replacement.as_bytes(), false)
}

/// Like [redact_diagnostic_with_replacement], preserving a `Bearer` / `Basic` scheme word on
/// `Authorization:` header lines (`Authorization: Bearer <replacement>`) and keeping bare
/// `Authorization:` / `Authorization: Bearer` headers intact for multi-line boundary scrubbers.
pub fn redact_diagnostic_preserving_auth_scheme(text: &str, replacement: &str) -> String {
    redact_with(text, &RULES.diagnostic, replacement.as_bytes(), true)
}

fn redact_with(
    text: &str,
    first: &[CompiledRule],
    replacement: &[u8],
    preserve_auth_scheme: bool,
) -> String {
    redact_buffer(
        text,
        first,
        replacement,
        preserve_auth_scheme,
        cards::TextEdges::WHOLE,
    )
}

/// [redact_text] for a buffer of a stream: `edges` says which of its ends are the stream's own.
pub(crate) fn redact_stream_buffer(text: &str, edges: cards::TextEdges) -> String {
    redact_buffer(text, &[], RULES.replacement.as_bytes(), false, edges)
}

fn redact_buffer(
    text: &str,
    first: &[CompiledRule],
    replacement: &[u8],
    preserve_auth_scheme: bool,
    edges: cards::TextEdges,
) -> String {
    // Registered live values first: they may have no shape a rule recognises.
    let live = live::redact_live(text, replacement);
    let snapshot = live.as_deref().unwrap_or(text);
    let out = redact_snapshot(
        snapshot.as_bytes(),
        first,
        &RULES.text,
        replacement,
        preserve_auth_scheme,
        edges,
    );
    // Only ASCII spans are replaced and kept spans are copied whole, so the text stays UTF-8.
    String::from_utf8(out)
        .unwrap_or_else(|bad| String::from_utf8_lossy(bad.as_bytes()).into_owned())
}

/// Single-pass exact-match replacement for `(needle, replacement)` pairs that are already sorted
/// longest-first and deduplicated. Replacement text is never re-scanned.
pub fn redact_exact_pairs_sorted(text: &str, pairs: &[(String, &str)]) -> String {
    if pairs.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'scan: while let Some(c) = rest.chars().next() {
        for (needle, replacement) in pairs {
            if !needle.is_empty() && rest.starts_with(needle.as_str()) {
                out.push_str(replacement);
                rest = &rest[needle.len()..];
                continue 'scan;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Single-pass longest-first exact-match replacement of opaque `needles` with `replacement`.
/// Empty needles are ignored and replacement text is never re-scanned.
pub fn redact_exact_needles<S: AsRef<str>>(text: &str, needles: &[S], replacement: &str) -> String {
    if needles.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    let mut sorted: Vec<&str> = needles
        .iter()
        .map(AsRef::as_ref)
        .filter(|s| !s.is_empty())
        .collect();
    if sorted.is_empty() {
        return text.to_owned();
    }
    sorted.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    sorted.dedup();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'scan: while let Some(c) = rest.chars().next() {
        for needle in &sorted {
            if rest.starts_with(needle) {
                out.push_str(replacement);
                rest = &rest[needle.len()..];
                continue 'scan;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// How [redact_url_userinfo_with_mode] handles the username part of `scheme://user:pass@host`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlUserinfoMode {
    /// Replaces the entire userinfo (`https://[REDACTED]@host`), protecting tokens passed as
    /// usernames (such as `https://<token>:x-oauth-basic@host`) while preserving bare `git@`.
    RedactWhole,
    /// Preserves the username when a non-empty password is present
    /// (`https://alice:[REDACTED]@host`), while redacting `token@`, `token:@`, and multi-`@`
    /// userinfo, and preserving bare `git@`.
    PreserveUsernameWithPassword,
}

/// Masks URL userinfo credentials (`scheme://user:pass@host`, `scheme://token:@host`, and
/// `scheme://token@host`) embedded anywhere in `text` with [replacement].
///
/// Redacts the entire userinfo (protecting tokens passed as usernames such as
/// `https://<token>:x-oauth-basic@host`) while preserving bare `git@` SSH userinfo
/// (`git+ssh://git@host/...`, `ssh://git@host/...`) and empty userinfo (`https://@host`,
/// `https://:@host`).
pub fn redact_url_userinfo(text: &str) -> String {
    redact_url_userinfo_with_mode(text, replacement(), UrlUserinfoMode::RedactWhole)
}

/// Like [redact_url_userinfo], writing `replacement` with the chosen [UrlUserinfoMode].
pub fn redact_url_userinfo_with_mode(
    text: &str,
    replacement: &str,
    mode: UrlUserinfoMode,
) -> String {
    const SCHEME: &str = "://";
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find(SCHEME) {
        let scheme_end = cursor + rel;
        let auth_start = scheme_end + SCHEME.len();
        let rest = &text[auth_start..];
        let angle_bracketed = text[..scheme_end]
            .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
            .ends_with('<');
        let auth_end_rel = rest
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(c, '/' | '?' | '#' | '"' | '\'')
                    || (angle_bracketed && c == '>')
            })
            .unwrap_or(rest.len());
        let authority = &rest[..auth_end_rel];
        if let Some(at_pos) = authority.rfind('@') {
            let userinfo = &authority[..at_pos];
            if !userinfo.is_empty() && userinfo != "git" && userinfo != ":" {
                out.push_str(&text[cursor..auth_start]);
                match mode {
                    UrlUserinfoMode::RedactWhole => {
                        out.push_str(replacement);
                    }
                    UrlUserinfoMode::PreserveUsernameWithPassword => {
                        if let Some((user, pass)) = userinfo.split_once(':') {
                            if user.contains('@') {
                                out.push_str(replacement);
                            } else if pass.is_empty() {
                                out.push_str(replacement);
                                out.push(':');
                            } else {
                                out.push_str(user);
                                out.push(':');
                                out.push_str(replacement);
                            }
                        } else {
                            out.push_str(replacement);
                        }
                    }
                }
                out.push('@');
                cursor = auth_start + at_pos + 1;
                continue;
            }
        }
        out.push_str(&text[cursor..auth_start]);
        cursor = auth_start;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Applies the shared credential ruleset recursively to a JSON value: every string and object key
/// passes [redact_text], and any non-null value under a key matching [is_secret_name] becomes
/// [replacement]. Colliding redacted keys are kept apart via [insert_apart].
pub fn redact_json_credentials(value: &mut serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::String(s) => {
            let redacted = redact_text(s);
            if redacted != *s {
                *s = redacted;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_json_credentials),
        Value::Object(map) => {
            for (key, mut v) in std::mem::take(map) {
                if is_secret_json_value(&key, &v) {
                    v = Value::from(replacement());
                } else {
                    redact_json_credentials(&mut v);
                }
                insert_apart(map, redact_text(&key), v);
            }
        }
        _ => {}
    }
}

/// Inserts under `key`, or under the first free `"<key> 2"`, `"<key> 3"`, ... when a key redacted
/// alike is already present, so redaction never merges two entries and drops a value.
pub fn insert_apart(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: String,
    value: serde_json::Value,
) {
    let key = if map.contains_key(&key) {
        let mut n = 2usize;
        loop {
            let candidate = format!("{key} {n}");
            if !map.contains_key(&candidate) {
                break candidate;
            }
            n += 1;
        }
    } else {
        key
    };
    map.insert(key, value);
}

/// The marker every redaction writes.
pub fn replacement() -> &'static str {
    &RULES.replacement
}

/// Which subset of the base secret-redaction ruleset to evaluate during outbound upload inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretMatchScope {
    /// All base rules from `rules.json` (`text` rules), matching [redact_text].
    AllText,
    /// Only high-confidence secret patterns (PEM keys, JWTs, prefixed provider API keys/tokens),
    /// skipping text-context heuristics and Luhn digit runs that false-positive on compiled
    /// binary string tables and numeric constants.
    HighConfidenceOnly,
}

/// Metadata for the first matched secret rule (never carries matched secret bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretMatch {
    pub rule_id: &'static str,
    pub start: usize,
    pub end: usize,
}

/// Finds the earliest base-ruleset match in `text` under `scope`, returning its rule ID and byte
/// span without mutating `text` or echoing matched bytes. Does not inspect registered live secrets
/// (use [find_first_live_secret_offset] for live-secret checks).
pub fn find_first_secret_match(text: &str, scope: SecretMatchScope) -> Option<SecretMatch> {
    let high_confidence_only = matches!(scope, SecretMatchScope::HighConfidenceOnly);
    let mut best: Option<(u32, SecretMatch)> = None;
    for_each_rule_match(
        text.as_bytes(),
        &RULES.text,
        RULES.replacement.as_bytes(),
        |rule| !(high_confidence_only && rule.is_text_context_only()),
        |start, end, priority, rule_id| {
            let found = SecretMatch {
                rule_id,
                start,
                end,
            };
            if start < end && best.is_none_or(|(rank, kept)| (start, priority) < (kept.start, rank))
            {
                best = Some((priority, found));
            }
        },
    );
    best.map(|(_, found)| found)
}

/// Every match of the high-confidence rules and of the rules named in `context_rules`, by start and then by rule order.
/// Matches can overlap: the caller knows which rule matters more to it.
pub fn find_secret_matches(text: &str, context_rules: &[&str]) -> Vec<SecretMatch> {
    let mut found = Vec::new();
    for_each_rule_match(
        text.as_bytes(),
        &RULES.text,
        RULES.replacement.as_bytes(),
        |rule| !rule.is_text_context_only() || context_rules.contains(&rule.id()),
        |start, end, priority, rule_id| {
            if start < end {
                found.push((
                    priority,
                    SecretMatch {
                        rule_id,
                        start,
                        end,
                    },
                ));
            }
        },
    );
    found.sort_by_key(|(priority, found)| (found.start, *priority));
    found.into_iter().map(|(_, found)| found).collect()
}

#[cfg(test)]
mod span_tests;
#[cfg(test)]
mod tests;
