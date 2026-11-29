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

use regex::bytes::{Captures, Regex};
use serde::Deserialize;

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
        pattern: String,
        flags: String,
        name_group: usize,
        keep: Vec<usize>,
        wrap: String,
        #[serde(default)]
        decode_name: Option<String>,
    },
    Luhn {
        pattern: String,
        flags: String,
        keep: Vec<usize>,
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
    /// One character class the character right after a match must not be in (the dialect has no
    /// lookahead); tested on that one byte.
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
                not_followed_by.map(|class| compile(&format!("^(?:{class})$"), ""));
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
    Compiled {
        replacement: rules.replacement,
        field_types: rules
            .fields
            .types
            .iter()
            .map(|t| t.to_ascii_lowercase())
            .collect(),
        field_autocomplete: rules
            .fields
            .autocomplete
            .iter()
            .map(|t| t.to_ascii_lowercase())
            .collect(),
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
    if field
        .r#type
        .as_deref()
        .is_some_and(|t| rules.field_types.contains(&t.to_ascii_lowercase()))
    {
        return true;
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

fn kept(caps: &Captures<'_>, keep: &[usize], out: &mut Vec<u8>) {
    for &g in keep {
        if let Some(m) = caps.get(g) {
            out.extend_from_slice(m.as_bytes());
        }
    }
}

fn apply_rule(
    text: &[u8],
    compiled: &CompiledRule,
    replacement: &[u8],
    secret_name: &Regex,
) -> Vec<u8> {
    compiled
        .regex
        .replace_all(text, |caps: &Captures<'_>| {
            let mut out = Vec::new();
            // No lookahead in the dialect: a match followed by a character in the rule's
            // notFollowedBy class is part of a longer run and stays as it is.
            let end = caps.get(0).map_or(0, |m| m.end());
            if let (Some(class), Some(next)) = (&compiled.not_followed_by, text.get(end))
                && class.is_match(std::slice::from_ref(next))
            {
                out.extend_from_slice(&caps[0]);
                return out;
            }
            match &compiled.rule {
                TextRule::Regex {
                    keep,
                    separator,
                    wrap,
                    ..
                } => {
                    kept(caps, keep, &mut out);
                    out.extend_from_slice(separator.as_bytes());
                    out.extend_from_slice(wrap.as_bytes());
                    out.extend_from_slice(replacement);
                    out.extend_from_slice(wrap.as_bytes());
                }
                TextRule::Named {
                    name_group,
                    keep,
                    wrap,
                    decode_name,
                    ..
                } => {
                    let raw = caps.get(*name_group).map_or(&b""[..], |m| m.as_bytes());
                    let name = match decode_name.as_deref() {
                        Some("percent-ascii") => decode_percent_ascii(raw),
                        Some("json-ascii") => decode_json_ascii(raw),
                        _ => raw.to_vec(),
                    };
                    if secret_name.is_match(&name) {
                        kept(caps, keep, &mut out);
                        out.extend_from_slice(wrap.as_bytes());
                        out.extend_from_slice(replacement);
                        out.extend_from_slice(wrap.as_bytes());
                    } else {
                        out.extend_from_slice(&caps[0]);
                    }
                }
                TextRule::Luhn {
                    keep,
                    digits_group,
                    min_digits,
                    max_digits,
                    ..
                } => {
                    let digits: Vec<u8> = caps
                        .get(*digits_group)
                        .map_or(&b""[..], |m| m.as_bytes())
                        .iter()
                        .copied()
                        .filter(u8::is_ascii_digit)
                        .collect();
                    let valid = (*min_digits..=*max_digits).contains(&digits.len())
                        && compiled
                            .issuer
                            .as_ref()
                            .is_none_or(|issuer| issuer.is_match(&digits))
                        && luhn(&digits);
                    if valid {
                        kept(caps, keep, &mut out);
                        out.extend_from_slice(replacement);
                    } else {
                        out.extend_from_slice(&caps[0]);
                    }
                }
            }
            out
        })
        .into_owned()
}

/// Replaces every secret the ruleset recognises in `text` with the replacement marker.
pub fn redact_text(text: &str) -> String {
    redact_with(text, &[])
}

/// The `diagnostic` profile, then [redact_text]'s rules, for diagnostic text a driver hands on (failed-turn
/// and exit reasons, RPC errors, probe messages): credential-named fields in free text, bare hex
/// runs of 32+ characters and short `sk-` keys. Not for logs or snapshots (it removes git SHAs).
pub fn redact_diagnostic(text: &str) -> String {
    // The profile first: its matches are wider (an `sk-` key with a `.` part), so a base rule
    // never cuts a credential short and leaves its tail behind (review r1).
    redact_with(text, &RULES.diagnostic)
}

fn redact_with(text: &str, first: &[CompiledRule]) -> String {
    let rules = &*RULES;
    let replacement = rules.replacement.as_bytes();
    let mut out = text.as_bytes().to_vec();
    for compiled in first.iter().chain(&rules.text) {
        out = apply_rule(&out, compiled, replacement, &rules.secret_name);
    }
    // Only ASCII spans are replaced and kept spans are copied whole, so the text stays UTF-8.
    String::from_utf8(out)
        .unwrap_or_else(|bad| String::from_utf8_lossy(bad.as_bytes()).into_owned())
}

/// The marker every redaction writes.
pub fn replacement() -> &'static str {
    &RULES.replacement
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Fixtures {
        fields: Vec<FieldCase>,
        texts: Vec<TextCase>,
        #[serde(rename = "diagnosticTexts")]
        diagnostic_texts: Vec<TextCase>,
    }
    #[derive(Deserialize)]
    struct FieldCase {
        field: FieldAttributes,
        sensitive: bool,
    }
    #[derive(Deserialize)]
    struct TextCase {
        input: String,
        output: String,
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
            assert_eq!(
                redact_diagnostic(&case.input),
                case.output,
                "{:?}",
                case.input
            );
            assert_eq!(
                redact_diagnostic(&case.output),
                case.output,
                "idempotent {:?}",
                case.output
            );
        }
        for case in &fixtures.texts {
            assert_eq!(redact_text(&case.input), case.output, "{:?}", case.input);
            assert_eq!(
                redact_text(&case.output),
                case.output,
                "idempotent {:?}",
                case.output
            );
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
}
