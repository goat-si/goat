//! Screenshot frame redaction decision logic split from `redact.rs`.

use super::redact_observe::secret_needles;
use super::{FieldDescriptor, contains_luhn_card_number, is_sensitive_field, redact_observed_text};
use crate::direct_cdp::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets};
use crate::direct_cdp::sensitive_redaction::contains_normalized_secret;

#[derive(Clone, Debug, Default)]
pub(crate) struct CollectedField {
    pub index: usize,
    pub type_: Option<String>,
    pub autocomplete: Option<String>,
    pub name: Option<String>,
    pub id: Option<String>,
    pub aria_label: Option<String>,
    pub placeholder: Option<String>,
    pub title: Option<String>,
    pub label_texts: Vec<String>,
    pub value: String,
    pub masked_by_css: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CollectedText {
    pub index: usize,
    pub text: String,
    /// Where the run starts on screen (its first box, CSS px): left, top and line height.
    pub at: Option<(f64, f64, f64)>,
    /// The page draws it as dots, so it says it is a secret.
    pub masked_by_css: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CollectedFrame {
    pub fields: Vec<CollectedField>,
    pub texts: Vec<CollectedText>,
    pub overflow: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameDecision {
    pub show: Vec<usize>,
    pub mask: Vec<usize>,
    pub mask_all_text: bool,
}

/// What a text run is checked against: the field values as they are, and every form the redactor
/// searches (field values and the cookies that count as secrets).
pub(super) struct FrameSecrets<'a> {
    values: &'a [String],
    redactor: Option<DynamicSecretRedactor>,
}

impl<'a> FrameSecrets<'a> {
    pub(super) fn new(secrets: &'a DynamicSecrets) -> Self {
        Self {
            values: &secrets.sensitive_values,
            redactor: DynamicSecretRedactor::strict(secrets),
        }
    }
}

pub(super) fn matches_secret(text: &str, secrets: &FrameSecrets<'_>) -> bool {
    let direct = secrets
        .values
        .iter()
        .filter(|s| !s.trim().is_empty())
        .flat_map(|s| secret_needles(s))
        .any(|s| {
            text.match_indices(&s).any(|(start, _)| {
                s.len() >= 4
                    || crate::direct_cdp::dynamic_secrets::word_boundaries(
                        text,
                        start,
                        start + s.len(),
                    )
            })
        });
    direct
        || contains_normalized_secret(text, secrets.values)
        || secrets.redactor.as_ref().is_some_and(|r| r.contains(text))
}

fn unsafe_text(text: &str, secrets: &FrameSecrets<'_>) -> bool {
    redact_observed_text(text) != text
        || contains_luhn_card_number(text)
        || matches_secret(text, secrets)
}

pub(crate) fn decide_screenshot_frame(
    frame: &CollectedFrame,
    secrets: &DynamicSecrets,
) -> FrameDecision {
    let secrets = &FrameSecrets::new(secrets);
    let show = frame
        .fields
        .iter()
        .filter(|f| {
            let d = FieldDescriptor {
                type_: f.type_.clone(),
                autocomplete: f.autocomplete.clone(),
                name: f.name.clone(),
                id: f.id.clone(),
                aria_label: f.aria_label.clone(),
                placeholder: f.placeholder.clone(),
                title: f.title.clone(),
                label_texts: f.label_texts.clone(),
                value: Some(f.value.clone()),
                masked_by_css: f.masked_by_css,
            };
            !is_sensitive_field(&d) && !unsafe_text(&f.value, secrets)
        })
        .map(|f| f.index)
        .collect();
    let mask = frame
        .texts
        .iter()
        .filter(|t| t.masked_by_css || unsafe_text(&t.text, secrets))
        .map(|t| t.index)
        .collect::<Vec<_>>();
    // A secret split across adjacent text runs (spans, inline nodes) is invisible to the per-run
    // check: the runs not already masked are joined (with and without a space between them) and
    // checked once more; a match that no single run explains masks every text run.
    let rest: Vec<&str> = frame
        .texts
        .iter()
        .filter(|t| !mask.contains(&t.index))
        .map(|t| t.text.as_str())
        .collect();
    let split_secret = unsafe_text(&rest.concat(), secrets)
        || unsafe_text(&rest.join(" "), secrets)
        || visual_order_unsafe(frame, &mask, secrets);
    FrameDecision {
        show,
        mask,
        mask_all_text: frame.overflow || split_secret,
    }
}

/// The unmasked runs in reading order on screen (row by row, left to right; runs whose boxes share
/// a line are one row), joined and checked: fragments that render side by side but sit apart in
/// the DOM are caught too. A run without a box cannot be placed: the check then fails closed.
fn visual_order_unsafe(
    frame: &CollectedFrame,
    masked: &[usize],
    secrets: &FrameSecrets<'_>,
) -> bool {
    let mut placed: Vec<(f64, f64, f64, &str)> = Vec::new();
    for text in frame.texts.iter().filter(|t| !masked.contains(&t.index)) {
        let Some((x, y, h)) = text
            .at
            .filter(|(x, y, h)| x.is_finite() && y.is_finite() && h.is_finite())
        else {
            return true;
        };
        placed.push((x, y, h, &text.text));
    }
    placed.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    let mut rows: Vec<Vec<(f64, &str)>> = Vec::new();
    let mut row_top = f64::NEG_INFINITY;
    let mut row_height = 0.0f64;
    for (x, y, h, text) in placed {
        if rows.is_empty() || y - row_top > row_height.max(h) / 2.0 {
            rows.push(Vec::new());
            row_top = y;
            row_height = h;
        }
        if let Some(row) = rows.last_mut() {
            row.push((x, text));
        }
    }
    let lines: Vec<String> = rows
        .into_iter()
        .map(|mut row| {
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
            row.into_iter().map(|(_, t)| t).collect::<Vec<_>>().concat()
        })
        .collect();
    unsafe_text(&lines.concat(), secrets) || unsafe_text(&lines.join(" "), secrets)
}
