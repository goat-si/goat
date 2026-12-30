//! Pages, frames and fields agents must not read: packages/secret-redaction/sensitive-surfaces.json.
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

/// The file, as committed.
pub const SENSITIVE_SURFACES_JSON: &str =
    include_str!("../../../packages/secret-redaction/sensitive-surfaces.json");

/// The host and path lists. The file's $comment says how each one matches.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SensitiveSurfaces {
    pub host_suffixes: Vec<String>,
    pub host_labels: Vec<String>,
    pub path_parts: Vec<String>,
    field_labels: FieldLabels,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FieldLabels {
    phrases: Vec<String>,
    words: Vec<String>,
    name_parts: Vec<String>,
    card_parts: Vec<String>,
    wide_parts: Vec<String>,
}

static SURFACES: LazyLock<SensitiveSurfaces> =
    LazyLock::new(|| match serde_json::from_str(SENSITIVE_SURFACES_JSON) {
        Ok(parsed) => parsed,
        Err(err) => panic!("sensitive-surfaces.json is valid: {err}"),
    });

static FIELD_HINT: LazyLock<Regex> = LazyLock::new(|| {
    let labels = &SURFACES.field_labels;
    let anywhere = [
        &labels.phrases,
        &labels.name_parts,
        &labels.card_parts,
        &labels.wide_parts,
    ]
    .into_iter()
    .flatten()
    .map(String::as_str)
    .collect::<Vec<_>>()
    .join("|");
    // ASCII word boundaries, as in JavaScript: a Korean particle may follow the word.
    let words = labels.words.join("|");
    match Regex::new(&format!(r"(?i)(?:{anywhere}|(?-u:\b)(?:{words})(?-u:\b))")) {
        Ok(regex) => regex,
        Err(err) => panic!("the field labels of sensitive-surfaces.json compile: {err}"),
    }
});

pub fn sensitive_surfaces() -> &'static SensitiveSurfaces {
    &SURFACES
}

/// Whether a field's name, label or other hint names a credential, a card or an identity number. The widest
/// reading of the lists: callers set ordinary words that hold a hint ("discard") aside first.
pub fn hints_at_sensitive_field(hint: &str) -> bool {
    FIELD_HINT.is_match(hint)
}
