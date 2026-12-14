//! The single secret redaction ruleset, Rust engine (lane P3-V, owner decision 2026-11-29). Its own
//! crate so the host (`goat2-host` `secrets::redact`) and the engine drivers (`goat2-engine-codex`
//! diagnostics) use one engine.
//!
//! The rules are data in `packages/secret-redaction/rules.json`, read here with `include_str!`; the
//! TypeScript engine in that package (which P3-B applies at capture time) reads the same file. Both
//! must pass `packages/secret-redaction/fixtures.json`: [tests] runs it here, vitest runs it there.
//! There is no second ruleset: other redaction in the host (for example the Codex driver's
//! `scrub.rs`) moves onto this one.

use std::sync::LazyLock;

use regex::bytes::Regex;
use serde::Deserialize;

mod spans;
use spans::{
    CardSpan, CredentialEdit, MarkerFormat, merge_card_lists, project_cards, render_cards,
    write_marker,
};

/// Exact values handed to running children, redacted by every call below while registered.
pub mod live;
pub use live::{
    LiveSecret, LiveSecretGroup, MIN_LIVE_SECRET_BYTES, StreamingRedactor, live_secret_count,
    max_live_secret_len, redact_live_values, register_live_secret, register_live_secret_variants,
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

#[derive(Deserialize)]
struct Rules {
    replacement: String,
    fields: FieldRules,
    #[serde(rename = "secretName")]
    secret_name: Pattern,
    text: Vec<TextRule>,
    /// Rules a named profile adds on top of `text` (only `diagnostic` today).
    #[serde(default)]
    profiles: std::collections::BTreeMap<String, Vec<TextRule>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FieldRules {
    types: Vec<String>,
    #[serde(default)]
    excluded_types: Vec<String>,
    autocomplete: Vec<String>,
    name_or_id_matches_secret_name: bool,
}

#[derive(Deserialize)]
struct Pattern {
    pattern: String,
    flags: String,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum TextRule {
    Regex {
        #[serde(default)]
        id: String,
        pattern: String,
        flags: String,
        keep: Vec<usize>,
        separator: String,
        /// Around the replacement ('"' keeps a JSON value a string).
        #[serde(default)]
        wrap: String,
        #[serde(default)]
        not_followed_by: Option<String>,
    },
    Named {
        #[serde(default)]
        id: String,
        pattern: String,
        flags: String,
        name_group: usize,
        keep: Vec<usize>,
        wrap: String,
        #[serde(default)]
        decode_name: Option<String>,
    },
    Luhn {
        id: String,
        pattern: String,
        flags: String,
        digits_group: usize,
        min_digits: usize,
        max_digits: usize,
        issuer_prefix: String,
        #[serde(default)]
        not_followed_by: Option<String>,
    },
}

/// The rules' dialect (rules.json comment): ASCII only, so Unicode is off and flag i folds ASCII
/// case only, as JavaScript RegExp without the u flag does. No other flag is used.
fn compile(pattern: &str, flags: &str) -> Regex {
    // Flags before the minus are on, after it off: `(?i-u)`.
    let mut prefix = String::from("(?");
    for flag in flags.chars() {
        match flag {
            'i' => prefix.push('i'),
            other => panic!("rules.json uses an unsupported regex flag {other:?}"),
        }
    }
    prefix.push_str("-u)");
    Regex::new(&format!("{prefix}{pattern}")).expect("rules.json patterns compile")
}

struct CompiledRule {
    rule: TextRule,
    regex: Regex,
    issuer: Option<Regex>,
    /// A pattern that must not match right after a match (the dialect has no lookahead); tested,
    /// anchored, on the text after the match.
    not_followed_by: Option<Regex>,
}

fn compile_rules(rules: Vec<TextRule>) -> Vec<CompiledRule> {
    rules
        .into_iter()
        .map(|rule| {
            let (regex, issuer, not_followed_by) = match &rule {
                TextRule::Regex {
                    pattern,
                    flags,
                    not_followed_by,
                    ..
                } => (compile(pattern, flags), None, not_followed_by.as_deref()),
                TextRule::Named {
                    pattern,
                    flags,
                    decode_name,
                    ..
                } => {
                    assert!(
                        matches!(
                            decode_name.as_deref(),
                            None | Some("percent-ascii" | "json-ascii")
                        ),
                        "rules.json uses an unknown decodeName {decode_name:?}"
                    );
                    (compile(pattern, flags), None, None)
                }
                TextRule::Luhn {
                    pattern,
                    flags,
                    issuer_prefix,
                    not_followed_by,
                    ..
                } => (
                    compile(pattern, flags),
                    Some(compile(issuer_prefix, "")),
                    not_followed_by.as_deref(),
                ),
            };
            let not_followed_by =
                not_followed_by.map(|pattern| compile(&format!("^(?:{pattern})"), ""));
            CompiledRule {
                rule,
                regex,
                issuer,
                not_followed_by,
            }
        })
        .collect()
}

struct Compiled {
    replacement: String,
    field_types: Vec<String>,
    excluded_field_types: Vec<String>,
    field_autocomplete: Vec<String>,
    name_or_id: bool,
    secret_name: Regex,
    text: Vec<CompiledRule>,
    diagnostic: Vec<CompiledRule>,
}

static RULES: LazyLock<Compiled> = LazyLock::new(|| {
    let rules: Rules = serde_json::from_str(RULES_JSON).expect("rules.json is valid");
    let mut profiles = rules.profiles;
    let diagnostic = compile_rules(profiles.remove("diagnostic").unwrap_or_default());
    assert!(
        profiles.is_empty(),
        "rules.json names an unknown profile {:?}",
        profiles.keys().collect::<Vec<_>>()
    );
    let text = compile_rules(rules.text);
    let lower = |list: &[String]| list.iter().map(|t| t.to_ascii_lowercase()).collect();
    Compiled {
        replacement: rules.replacement,
        field_types: lower(&rules.fields.types),
        excluded_field_types: lower(&rules.fields.excluded_types),
        field_autocomplete: lower(&rules.fields.autocomplete),
        name_or_id: rules.fields.name_or_id_matches_secret_name,
        secret_name: compile(&rules.secret_name.pattern, &rules.secret_name.flags),
        text,
        diagnostic,
    }
});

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

/// %XX escapes decoded only where they encode ASCII; anything else stays as written (as the TS
/// engine does).
fn decode_percent_ascii(value: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        if value[i] == b'%'
            && i + 2 < value.len()
            && let (Some(hi), Some(lo)) = (hex(value[i + 1]), hex(value[i + 2]))
            && hi < 8
        {
            out.push(hi * 16 + lo);
            i += 3;
            continue;
        }
        out.push(value[i]);
        i += 1;
    }
    out
}

/// JSON string escapes decoded; a \uXXXX escape only below 0x80, any other code unit becomes U+FFFD
/// (no pattern matches it, as in the TS engine). Anything that is not a valid escape stays as written.
fn decode_json_ascii(value: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        if value[i] == b'\\' && i + 1 < value.len() {
            let simple = match value[i + 1] {
                b'"' => Some(b'"'),
                b'\\' => Some(b'\\'),
                b'/' => Some(b'/'),
                b'b' => Some(0x08),
                b'f' => Some(0x0c),
                b'n' => Some(b'\n'),
                b'r' => Some(b'\r'),
                b't' => Some(b'\t'),
                _ => None,
            };
            if let Some(byte) = simple {
                out.push(byte);
                i += 2;
                continue;
            }
            if value[i + 1] == b'u'
                && i + 5 < value.len()
                && let Some(code) = value[i + 2..i + 6]
                    .iter()
                    .try_fold(0u32, |acc, &b| hex(b).map(|d| acc * 16 + d))
            {
                if code < 0x80 {
                    out.push(code as u8);
                } else {
                    out.extend_from_slice("\u{fffd}".as_bytes());
                }
                i += 6;
                continue;
            }
        }
        out.push(value[i]);
        i += 1;
    }
    out
}

fn luhn(digits: &[u8]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let mut d = u32::from(b - b'0');
            if i % 2 == 1 {
                d *= 2;
                if d > 9 {
                    d -= 9;
                }
            }
            d
        })
        .sum();
    sum.is_multiple_of(10)
}

// Exact bounded lowercase UUID, goat[-/] plus eight hex digits, or lowercase-letter
// prefix plus underscore and 32 hex digits are exempt. An adversary can disguise a
// card as one of these IDs; this rule protects against accidental exposure only.
fn inside_generated_id(text: &[u8], start: usize, end: usize) -> bool {
    static ID: LazyLock<Regex> = LazyLock::new(|| {
        compile(
            r"^(?:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|goat[-/][0-9a-f]{8})$",
            "",
        )
    });
    let bounded = |a: usize, b: usize| {
        let token_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
        (a == 0 || !token_char(text[a - 1])) && (b == text.len() || !token_char(text[b]))
    };
    for at in end.saturating_sub(36)..=start {
        for len in [36, 13] {
            let Some(token) = text.get(at..at + len) else {
                continue;
            };
            if at + len >= end && bounded(at, at + len) && ID.is_match(token) {
                return true;
            }
        }
    }
    // A lower-case alphabetic prefix can have any length; locate the underscore within
    // 33 bytes of the candidate end (underscore plus suffix), and check the whole token.
    for underscore in end.saturating_sub(33)..=start {
        let Some(suffix) = text.get(underscore..underscore + 33) else {
            continue;
        };
        if suffix[0] != b'_'
            || underscore + 33 < end
            || !suffix[1..]
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            continue;
        }
        let mut at = underscore;
        while at > 0 && text[at - 1].is_ascii_lowercase() {
            at -= 1;
        }
        if at < underscore && bounded(at, underscore + 33) {
            return true;
        }
    }
    false
}

// Find both card grammars on the original input. Card validation and generated-ID boundaries
// depend on bytes that a credential rule (or another card) may already cover.
fn find_cards(text: &[u8], rules: &[CompiledRule]) -> Vec<CardSpan> {
    let mut cards = Vec::new();
    for compiled in rules {
        let mut spans = Vec::new();
        let TextRule::Luhn {
            id,
            digits_group,
            min_digits,
            max_digits,
            ..
        } = &compiled.rule
        else {
            continue;
        };
        let prefixed = id == "card-number-alphanumeric-prefix";
        let mut search = 0;
        while search < text.len() {
            let caps = if prefixed {
                compiled.regex.captures(&text[search..])
            } else {
                compiled.regex.captures_at(text, search)
            };
            let Some(caps) = caps else { break };
            let candidate = caps
                .get(*digits_group)
                .expect("card rule captured its digits group");
            let base = if prefixed { search } else { 0 };
            let start = base + candidate.start();
            let end = base + candidate.end();
            let digits: Vec<u8> = candidate
                .as_bytes()
                .iter()
                .copied()
                .filter(u8::is_ascii_digit)
                .collect();
            if compiled
                .not_followed_by
                .as_ref()
                .is_none_or(|p| !p.is_match(&text[end..]))
                && !inside_generated_id(text, start, end)
                && (*min_digits..=*max_digits).contains(&digits.len())
                && compiled.issuer.as_ref().is_none_or(|p| p.is_match(&digits))
                && luhn(&digits)
            {
                spans.push(CardSpan {
                    start,
                    end,
                    format: None,
                });
            }
            if prefixed {
                search = end;
                while search < text.len()
                    && (text[search].is_ascii_digit()
                        || (text[search] == b'-'
                            && text.get(search + 1).is_some_and(u8::is_ascii_digit)))
                {
                    search += 1;
                }
            } else {
                search = start + 1;
            }
        }
        cards = merge_card_lists(cards, spans);
    }
    cards
}

fn apply_credential_rule(
    text: &mut Vec<u8>,
    cards: &mut Vec<CardSpan>,
    compiled: &CompiledRule,
    replacement: &[u8],
    preserve_auth_scheme: bool,
) {
    let (keep, separator, wrap, auth_header) = match &compiled.rule {
        TextRule::Regex {
            id,
            keep,
            separator,
            wrap,
            ..
        } => (
            keep,
            separator.as_bytes(),
            wrap,
            preserve_auth_scheme && id == "header-line",
        ),
        TextRule::Named { keep, wrap, .. } => (keep, &b""[..], wrap, false),
        TextRule::Luhn { .. } => return,
    };

    let mut out = Vec::new();
    let mut edits = Vec::new();
    let mut emitted = 0;
    for caps in compiled.regex.captures_iter(text) {
        let whole = caps.get(0).expect("whole match");
        let end = whole.end();
        if compiled
            .not_followed_by
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(&text[end..]))
        {
            continue;
        }
        if let TextRule::Named {
            name_group,
            decode_name,
            ..
        } = &compiled.rule
        {
            let raw = caps.get(*name_group).map_or(&b""[..], |m| m.as_bytes());
            let name = match decode_name.as_deref() {
                Some("percent-ascii") => decode_percent_ascii(raw),
                Some("json-ascii") => decode_json_ascii(raw),
                _ => raw.to_vec(),
            };
            if !RULES.secret_name.is_match(&name) {
                continue;
            }
        }
        // The keep captures cover the contiguous prefix of the match.
        let start = whole.start()
            + keep
                .iter()
                .filter_map(|&g| caps.get(g))
                .map(|m| m.len())
                .sum::<usize>();
        if matches!(&compiled.rule, TextRule::Named { id, .. } if id == "query-secret-param") {
            let value = &text[start..end];
            if value == replacement || value.eq_ignore_ascii_case(b"%5BREDACTED%5D") {
                continue;
            }
        }
        let mut prefix = separator.to_vec();
        if auth_header
            && caps
                .get(2)
                .is_some_and(|header| is_authorization_header(header.as_bytes()))
        {
            let trimmed = trim_ascii_spaces(&text[start..end]);
            if trimmed.is_empty() {
                continue;
            }
            if let Some((scheme, rest)) = split_auth_scheme(trimmed) {
                // Leave a bare scheme for the multi-line boundary scrubber.
                if rest.is_empty() {
                    continue;
                }
                prefix.extend_from_slice(scheme);
                prefix.push(b' ');
            }
        }
        prefix.extend_from_slice(wrap.as_bytes());
        let format = MarkerFormat {
            prefix,
            suffix: wrap.as_bytes().to_vec(),
        };
        out.extend_from_slice(&text[emitted..start]);
        let output_start = out.len();
        write_marker(&mut out, replacement, Some(&format));
        if !cards.is_empty() {
            edits.push(CredentialEdit {
                start,
                end,
                output_start,
                output_end: out.len(),
                format,
            });
        }
        emitted = end;
    }
    if emitted != 0 || !out.is_empty() {
        out.extend_from_slice(&text[emitted..]);
        *text = out;
    }
    if !edits.is_empty() {
        *cards = project_cards(std::mem::take(cards), &edits);
    }
}

fn is_authorization_header(header: &[u8]) -> bool {
    const AUTH: &[u8] = b"authorization";
    header
        .windows(AUTH.len())
        .any(|w| w.eq_ignore_ascii_case(AUTH))
}

fn trim_ascii_spaces(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\t'))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn split_auth_scheme(trimmed: &[u8]) -> Option<(&[u8], &[u8])> {
    for scheme_len in [6usize, 5usize] {
        let Some(prefix) = trimmed.get(..scheme_len) else {
            continue;
        };
        if (scheme_len == 6 && prefix.eq_ignore_ascii_case(b"bearer"))
            || (scheme_len == 5 && prefix.eq_ignore_ascii_case(b"basic"))
        {
            let rest = &trimmed[scheme_len..];
            if rest.is_empty() {
                return Some((prefix, rest));
            }
            if matches!(rest[0], b' ' | b'\t') {
                return Some((prefix, trim_ascii_spaces(rest)));
            }
        }
    }
    None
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
    // Registered live values first: they may have no shape a rule recognises.
    let live = live::redact_live(text, replacement);
    let text = live.as_deref().unwrap_or(text);
    let rules = &*RULES;
    let mut cards = find_cards(text.as_bytes(), &rules.text);
    let mut out = text.as_bytes().to_vec();
    for compiled in first.iter().chain(&rules.text) {
        apply_credential_rule(
            &mut out,
            &mut cards,
            compiled,
            replacement,
            preserve_auth_scheme,
        );
    }
    if out != text.as_bytes() {
        // A credential replacement can expose a new card boundary, e.g. after an AWS key.
        cards = merge_card_lists(cards, find_cards(&out, &rules.text));
    }
    if !cards.is_empty() {
        out = render_cards(&out, cards, replacement);
    }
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
    'scan: while !rest.is_empty() {
        for (needle, replacement) in pairs {
            if !needle.is_empty() && rest.starts_with(needle.as_str()) {
                out.push_str(replacement);
                rest = &rest[needle.len()..];
                continue 'scan;
            }
        }
        let c = rest.chars().next().expect("non-empty");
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
    'scan: while !rest.is_empty() {
        for needle in &sorted {
            if rest.starts_with(needle) {
                out.push_str(replacement);
                rest = &rest[needle.len()..];
                continue 'scan;
            }
        }
        let c = rest.chars().next().expect("non-empty");
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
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
                if is_secret_name(&key) && !v.is_null() {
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
        (2..)
            .map(|n| format!("{key} {n}"))
            .find(|k| !map.contains_key(k))
            .expect("a free key")
    } else {
        key
    };
    map.insert(key, value);
}

/// The marker every redaction writes.
pub fn replacement() -> &'static str {
    &RULES.replacement
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_exclusion_requires_a_bounded_canonical_token() {
        let uuid = b"aaaa4111-1111-1111-1111-aaaaaaaaaaaa";
        assert!(inside_generated_id(uuid, 4, 23));
        assert!(!inside_generated_id(
            b"xaaaa4111-1111-1111-1111-aaaaaaaaaaaa",
            5,
            24
        ));
        assert!(!inside_generated_id(
            b"aaaa4111-1111-1111-1111-aaaaaaaaaaag",
            4,
            23
        ));
        assert!(!inside_generated_id(
            b"AAAA4111-1111-1111-1111-aaaaaaaaaaaa",
            4,
            23
        ));
        assert!(inside_generated_id(
            b"bot_aaaa4111111111111111aaaaaaaaaaaa",
            8,
            24
        ));
        assert!(inside_generated_id(
            b"bot_aaaa4111111141118111aaaaaaaaaaaa",
            8,
            24
        ));
        assert!(!inside_generated_id(
            b"Bot_aaaa4111111111111111aaaaaaaaaaaa",
            8,
            24
        ));
        assert!(!inside_generated_id(
            b"goat-aaaaaaaa-4111111111111111",
            14,
            30
        ));
        assert!(!inside_generated_id(
            b"goat-aaaaaaa-4111111111111111",
            13,
            29
        ));
    }

    #[derive(Deserialize)]
    struct Fixtures {
        fields: Vec<FieldCase>,
        texts: Vec<TextCase>,
        #[serde(rename = "overlapPrefixes")]
        overlap_prefixes: Vec<String>,
        #[serde(rename = "overlapCards")]
        overlap_cards: Vec<String>,
        #[serde(rename = "diagnosticTexts")]
        diagnostic_texts: Vec<TextCase>,
    }
    #[derive(Deserialize)]
    struct FieldCase {
        field: FieldAttributes,
        sensitive: bool,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct TextCase {
        #[serde(default)]
        input: Option<String>,
        #[serde(default, rename = "inputParts")]
        input_parts: Option<Vec<String>>,
        #[serde(default)]
        output: Option<String>,
        #[serde(default, rename = "outputParts")]
        output_parts: Option<Vec<String>>,
    }

    impl TextCase {
        fn resolve(direct: Option<&str>, parts: Option<&[String]>, field: &str) -> String {
            match (direct, parts) {
                (Some(value), None) => value.to_owned(),
                (None, Some(chunks)) => {
                    assert!(!chunks.is_empty(), "fixture {field}Parts must not be empty");
                    chunks.concat()
                }
                _ => panic!("fixture must specify exactly one of {field} or {field}Parts"),
            }
        }

        fn input(&self) -> String {
            Self::resolve(self.input.as_deref(), self.input_parts.as_deref(), "input")
        }

        fn output(&self) -> String {
            Self::resolve(
                self.output.as_deref(),
                self.output_parts.as_deref(),
                "output",
            )
        }
    }

    fn fixtures() -> Fixtures {
        serde_json::from_str(FIXTURES_JSON).unwrap()
    }

    // Drift test (owner): the same fixtures the TypeScript engine runs (vitest,
    // packages/secret-redaction/test/fixtures.test.ts).
    #[test]
    fn the_shared_fixtures_pass() {
        let fixtures = fixtures();
        for case in &fixtures.fields {
            assert_eq!(
                is_sensitive_field(&case.field),
                case.sensitive,
                "{:?}",
                case.field
            );
        }
        for case in &fixtures.diagnostic_texts {
            let input = case.input();
            let output = case.output();
            assert_eq!(redact_diagnostic(&input), output, "{input:?}");
            assert_eq!(redact_diagnostic(&output), output, "idempotent {output:?}");
        }
        for case in &fixtures.texts {
            let input = case.input();
            let output = case.output();
            assert_eq!(redact_text(&input), output, "{input:?}");
            assert_eq!(redact_text(&output), output, "idempotent {output:?}");
        }
    }

    #[test]
    fn neighboring_cards_survive_overlapping_candidates_and_ids() {
        let fixtures = fixtures();
        for prefix in &fixtures.overlap_prefixes {
            for card in &fixtures.overlap_cards {
                let input = format!("{prefix} {card}");
                let output = redact_text(&input);
                assert!(output.ends_with("[REDACTED]"), "{input:?}: {output:?}");
            }
        }
    }

    // Owner: the include_str! path stays valid from the crate (workspace-relative).
    #[test]
    fn the_ruleset_is_read_from_the_workspace_package() {
        let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let on_disk = std::fs::read_to_string(workspace.join(RULES_PATH)).unwrap();
        assert_eq!(on_disk, RULES_JSON);
        let fixtures =
            std::fs::read_to_string(workspace.join("packages/secret-redaction/fixtures.json"))
                .unwrap();
        assert_eq!(fixtures, FIXTURES_JSON);
        let package: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(workspace.join("packages/secret-redaction/package.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(package["name"], "@goat2/secret-redaction");
        // Every rule compiles, and the ruleset points maintainers to the fixtures.
        assert!(!RULES.text.is_empty());
        assert!(RULES_JSON.contains("fixtures.json"));
    }

    #[test]
    fn custom_replacement_and_auth_scheme_preservation_work() {
        assert_eq!(
            redact_text_with_replacement("key=sk-proj-ABCDEFGHIJKLMNOP1234", "***"),
            "key=***"
        );
        assert_eq!(
            redact_text_with_replacement("🔑 --password=4111 1111 1111 1111", "***"),
            "🔑 --password=***"
        );
        assert_eq!(
            redact_diagnostic_with_replacement(
                "auth failed: bearer abcdefgh12345678",
                "[redacted]"
            ),
            "auth failed: bearer [redacted]"
        );
        assert_eq!(
            redact_diagnostic_preserving_auth_scheme(
                "Invalid config\nAuthorization: Bearer secret-token-value\nCookie: a=1",
                "[redacted]"
            ),
            "Invalid config\nAuthorization: Bearer [redacted]\nCookie: [redacted]"
        );
        assert_eq!(
            redact_diagnostic_preserving_auth_scheme(
                "Authorization: Basic dXNlcjpwYXNz",
                "[redacted]"
            ),
            "Authorization: Basic [redacted]"
        );
        // Bare `Authorization: Bearer` with no value stays intact for multi-line boundary logic,
        // whereas `Cookie: Bearer` is not an Authorization header and is redacted.
        assert_eq!(
            redact_diagnostic_preserving_auth_scheme("Authorization: Bearer", "[redacted]"),
            "Authorization: Bearer"
        );
        assert_eq!(
            redact_diagnostic_preserving_auth_scheme("Cookie: Bearer", "[redacted]"),
            "Cookie: [redacted]"
        );
        // Idempotent on already-redacted header lines.
        assert_eq!(
            redact_diagnostic_preserving_auth_scheme(
                "Authorization: Bearer [redacted]",
                "[redacted]"
            ),
            "Authorization: Bearer [redacted]"
        );
    }

    #[test]
    fn exact_needles_and_json_credentials_helpers_work() {
        let scrubbed = redact_exact_needles(
            "prefix secret-longer and secret end",
            &["secret", "secret-longer"],
            "[redacted]",
        );
        assert_eq!(scrubbed, "prefix [redacted] and [redacted] end");

        let mut value = serde_json::json!({
            "apiKey": "my-value",
            "token": null,
            "note": "Authorization: Bearer abcdefgh12345678",
        });
        redact_json_credentials(&mut value);
        assert_eq!(value["apiKey"], replacement());
        assert!(value["token"].is_null());
        assert_eq!(value["note"], "Authorization: [REDACTED]");
    }

    #[test]
    fn rules_v2_json_credentials_and_adversarial_json_escapes_work() {
        let mut value = serde_json::json!({
            "repo": concat!(
                "https://oauth2:",
                "gl",
                "pat-",
                "1234567890abcdefghij@gitlab.com/org/repo.git"
            ),
            "xai": concat!("xa", "i-", "AbCdEfGhIjKlMnOpQrSt123456"),
            "google": concat!("AI", "za", "SyDaGmWKa4JsXZ-HjUFqISLan0912345678"),
            "slack": concat!("xa", "pp-", "1-A0123456789-1234567890123-abcdef0123456789"),
            "mcp": concat!("goat", "_mcp_", "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcde"),
            "share": concat!("g2", "s1.", "ey", "J2IjoxfQ.dGVzdHNpZ25hdHVyZQ"),
            "jwe": concat!(
                "ey",
                "JhbGciOiJkaXIiLCJlbmMiOiJBMjU2R0NNIn0..48V1_ALb6US04U3b.5eym8TW_c8SuK0lt.XFBoMYUZodetZdvTiFvSkQ"
            ),
            "pem": concat!(
                "-----BE",
                "GIN PRI",
                "VATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC\n-----EN",
                "D PRI",
                "VATE KEY-----"
            ),
            "bearer": "bearer abcdefgh12345678",
            "basic": "basic dXNlcjpwYXNz",
            "prose": "In Basic Information and basic implementation",
            "sha": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        });
        redact_json_credentials(&mut value);
        assert_eq!(
            value["repo"],
            "https://oauth2:[REDACTED]@gitlab.com/org/repo.git"
        );
        assert_eq!(value["xai"], "[REDACTED]");
        assert_eq!(value["google"], "[REDACTED]");
        assert_eq!(value["slack"], "[REDACTED]");
        assert_eq!(value["mcp"], "[REDACTED]");
        assert_eq!(value["share"], "[REDACTED]");
        assert_eq!(value["jwe"], "[REDACTED]");
        assert_eq!(value["pem"], "[REDACTED]");
        assert_eq!(value["bearer"], "bearer [REDACTED]");
        assert_eq!(value["basic"], "basic [REDACTED]");
        assert_eq!(
            value["prose"],
            "In Basic Information and basic implementation"
        );
        assert_eq!(
            value["sha"],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        let pathological = format!("\"token\":\"{}", "\\\"".repeat(20_000));
        assert_eq!(redact_text(&pathological), pathological);
    }
}
