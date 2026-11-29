//! The single secret redaction ruleset, Rust engine (lane P3-V, owner decision 2026-11-29).
//!
//! The rules are data in `packages/secret-redaction/rules.json`, read here with `include_str!`; the
//! TypeScript engine in that package (which P3-B applies at capture time) reads the same file. Both
//! must pass `packages/secret-redaction/fixtures.json`: [tests] runs it here, vitest runs it there.
//! There is no second ruleset: other redaction in the host (for example the Codex driver's
//! `scrub.rs`) moves onto this one.

use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

/// The ruleset, as committed (workspace-relative path, checked by a test).
pub const RULES_JSON: &str = include_str!("../../../../packages/secret-redaction/rules.json");
/// The shared fixtures both engines must pass.
pub const FIXTURES_JSON: &str = include_str!("../../../../packages/secret-redaction/fixtures.json");
/// The workspace-relative path of [RULES_JSON].
pub const RULES_PATH: &str = "packages/secret-redaction/rules.json";

#[derive(Deserialize)]
struct Rules {
    replacement: String,
    fields: FieldRules,
    #[serde(rename = "secretName")]
    secret_name: Pattern,
    text: Vec<TextRule>,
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
    },
    Named {
        pattern: String,
        flags: String,
        name_group: usize,
        keep: Vec<usize>,
        wrap: String,
    },
    Luhn {
        pattern: String,
        flags: String,
        keep: Vec<usize>,
        digits_group: usize,
        min_digits: usize,
        max_digits: usize,
    },
}

/// JavaScript flags (i, m) as an inline Rust prefix; the rules use no other flag.
fn compile(pattern: &str, flags: &str) -> Regex {
    let mut prefix = String::new();
    for flag in flags.chars() {
        match flag {
            'i' | 'm' => prefix.push(flag),
            other => panic!("rules.json uses an unsupported regex flag {other:?}"),
        }
    }
    let full = if prefix.is_empty() {
        pattern.to_owned()
    } else {
        format!("(?{prefix}){pattern}")
    };
    Regex::new(&full).expect("rules.json patterns compile")
}

struct Compiled {
    replacement: String,
    field_types: Vec<String>,
    field_autocomplete: Vec<String>,
    name_or_id: bool,
    secret_name: Regex,
    text: Vec<(TextRule, Regex)>,
}

static RULES: LazyLock<Compiled> = LazyLock::new(|| {
    let rules: Rules = serde_json::from_str(RULES_JSON).expect("rules.json is valid");
    let text = rules
        .text
        .into_iter()
        .map(|rule| {
            let regex = match &rule {
                TextRule::Regex { pattern, flags, .. }
                | TextRule::Named { pattern, flags, .. }
                | TextRule::Luhn { pattern, flags, .. } => compile(pattern, flags),
            };
            (rule, regex)
        })
        .collect();
    Compiled {
        replacement: rules.replacement,
        field_types: rules
            .fields
            .types
            .iter()
            .map(|t| t.to_lowercase())
            .collect(),
        field_autocomplete: rules
            .fields
            .autocomplete
            .iter()
            .map(|t| t.to_lowercase())
            .collect(),
        name_or_id: rules.fields.name_or_id_matches_secret_name,
        secret_name: compile(&rules.secret_name.pattern, &rules.secret_name.flags),
        text,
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
        .is_some_and(|t| rules.field_types.contains(&t.to_lowercase()))
    {
        return true;
    }
    let autocomplete = field.autocomplete.as_deref().unwrap_or("").to_lowercase();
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
            .any(|value| rules.secret_name.is_match(value))
}

/// Whether a name (a field, header, JSON key or query parameter) names a credential.
pub fn is_secret_name(name: &str) -> bool {
    RULES.secret_name.is_match(name)
}

fn luhn(digits: &str) -> bool {
    let sum: u32 = digits
        .bytes()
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

fn kept(caps: &regex::Captures<'_>, keep: &[usize]) -> String {
    keep.iter()
        .map(|&g| caps.get(g).map_or("", |m| m.as_str()))
        .collect()
}

/// Replaces every secret the ruleset recognises in `text` with the replacement marker.
pub fn redact_text(text: &str) -> String {
    let rules = &*RULES;
    let mut out = text.to_owned();
    for (rule, regex) in &rules.text {
        out = regex
            .replace_all(&out, |caps: &regex::Captures<'_>| match rule {
                TextRule::Regex {
                    keep, separator, ..
                } => format!("{}{separator}{}", kept(caps, keep), rules.replacement),
                TextRule::Named {
                    name_group,
                    keep,
                    wrap,
                    ..
                } => {
                    let name = caps.get(*name_group).map_or("", |m| m.as_str());
                    if rules.secret_name.is_match(name) {
                        format!("{}{wrap}{}{wrap}", kept(caps, keep), rules.replacement)
                    } else {
                        caps[0].to_owned()
                    }
                }
                TextRule::Luhn {
                    keep,
                    digits_group,
                    min_digits,
                    max_digits,
                    ..
                } => {
                    let digits: String = caps
                        .get(*digits_group)
                        .map_or("", |m| m.as_str())
                        .chars()
                        .filter(|c| c.is_ascii_digit())
                        .collect();
                    if (*min_digits..=*max_digits).contains(&digits.len()) && luhn(&digits) {
                        format!("{}{}", kept(caps, keep), rules.replacement)
                    } else {
                        caps[0].to_owned()
                    }
                }
            })
            .into_owned();
    }
    out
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
