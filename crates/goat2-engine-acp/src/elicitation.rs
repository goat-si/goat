//! ACP elicitation forms as GOAT questions, and answers back to typed form content.
//!
//! v1: `packages/provider-acp/src/server/elicitationForm.ts` (`parseElicitationForm`,
//! `withOptionalChoices`), same rules: unaskable forms are declined, answers are typed as the schema
//! declares them, `<id>__other` / `<id>_other` companions fold into their single choice.

use std::collections::{BTreeSet, HashMap};

use goat2_contracts::{UserInputOption, UserInputQuestion};
use serde_json::{Map, Number, Value};

/// Synthetic question ID for zero-field form elicitations rendered as Allow/Deny.
pub const ZERO_FIELD_CONFIRM_ID: &str = "__confirm";

#[derive(Debug, Clone)]
enum Field {
    Text {
        min_length: Option<usize>,
        max_length: Option<usize>,
    },
    Number {
        integer: bool,
    },
    Boolean,
    Choice {
        values: BTreeSet<String>,
    },
    MultiChoice {
        values: BTreeSet<String>,
        min: u64,
        max: Option<u64>,
    },
}

/// A parsed form: the questions to ask and how answers become content.
#[derive(Debug, Clone)]
pub struct ElicitationForm {
    pub questions: Vec<UserInputQuestion>,
    fields: Vec<(String, Field)>,
    required: BTreeSet<String>,
    companions: HashMap<String, String>,
    folded: BTreeSet<String>,
    allow_other: bool,
    zero_field: bool,
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn option(label: String, description: String, value: String) -> UserInputOption {
    UserInputOption {
        label,
        description,
        value: Some(value),
        preview: None,
    }
}

fn enum_options(entries: Option<&Value>) -> Option<Vec<UserInputOption>> {
    let entries = entries?.as_array()?;
    if entries.is_empty() || !entries.iter().all(Value::is_string) {
        return None;
    }
    let values: Vec<&str> = entries.iter().filter_map(Value::as_str).collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for value in &values {
        *counts.entry(value.trim()).or_default() += 1;
    }
    let quoted = |v: &str| serde_json::to_string(v).unwrap_or_default();
    let mut options: Vec<UserInputOption> = values
        .iter()
        .map(|value| {
            let plain = value.trim();
            let label = if !plain.is_empty() && counts.get(plain) == Some(&1) {
                plain.to_owned()
            } else {
                quoted(value)
            };
            option(label.clone(), label, (*value).to_owned())
        })
        .collect();
    let labels: BTreeSet<&str> = options.iter().map(|o| o.label.as_str()).collect();
    if labels.len() != options.len() {
        for entry in &mut options {
            let label = quoted(entry.value.as_deref().unwrap_or_default());
            entry.label = label.clone();
            entry.description = label;
        }
    }
    Some(options)
}

fn titled_option(entry: &Value) -> Option<UserInputOption> {
    let value = entry.get("const")?.as_str()?;
    let label = text(entry.get("title"))
        .or_else(|| text(entry.get("const")))
        .unwrap_or_else(|| serde_json::to_string(value).unwrap_or_default());
    let description = text(entry.get("description")).unwrap_or_else(|| label.clone());
    Some(option(label, description, value.to_owned()))
}

fn has_distinct_labels(options: &[UserInputOption]) -> bool {
    let labels: BTreeSet<&str> = options.iter().map(|o| o.label.as_str()).collect();
    labels.len() == options.len()
}

fn quoted_option(mut option: UserInputOption) -> UserInputOption {
    let label =
        serde_json::to_string(option.value.as_deref().unwrap_or(&option.label)).unwrap_or_default();
    if option.description == option.label {
        option.description = label.clone();
    }
    option.label = label;
    option
}

/// T3Code #48427: colliding labels show their quoted values; quote every value if those still
/// collide.
fn distinct_labels(options: Vec<UserInputOption>) -> Vec<UserInputOption> {
    if has_distinct_labels(&options) {
        return options;
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for entry in &options {
        *counts.entry(entry.label.clone()).or_default() += 1;
    }
    let relabeled: Vec<UserInputOption> = options
        .iter()
        .cloned()
        .map(|entry| {
            if counts.get(&entry.label) == Some(&1) {
                entry
            } else {
                quoted_option(entry)
            }
        })
        .collect();
    if has_distinct_labels(&relabeled) {
        relabeled
    } else {
        options.into_iter().map(quoted_option).collect()
    }
}

fn choice_options(entries: Option<&Value>) -> Option<Vec<UserInputOption>> {
    let entries = entries?.as_array()?;
    if entries.is_empty() {
        return None;
    }
    let options: Vec<UserInputOption> = entries.iter().map(titled_option).collect::<Option<_>>()?;
    Some(distinct_labels(options))
}

fn option_value(option: &UserInputOption) -> String {
    option.value.clone().unwrap_or_else(|| option.label.clone())
}

fn parse_length_bound(property: &Map<String, Value>, key: &str) -> Result<Option<usize>, ()> {
    match property.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .map(Some)
            .ok_or(()),
    }
}

fn parse_field(property: &Map<String, Value>) -> Option<(Field, Vec<UserInputOption>)> {
    match property.get("type").and_then(Value::as_str) {
        Some("string") => {
            let enum_ = property.get("enum").filter(|v| !v.is_null());
            let one_of = property.get("oneOf").filter(|v| !v.is_null());
            if enum_.is_none() && one_of.is_none() {
                let min_length = parse_length_bound(property, "minLength").ok()?;
                let max_length = parse_length_bound(property, "maxLength").ok()?;
                if let (Some(min), Some(max)) = (min_length, max_length)
                    && min > max
                {
                    return None;
                }
                return Some((
                    Field::Text {
                        min_length,
                        max_length,
                    },
                    vec![],
                ));
            }
            let options = if one_of.is_some_and(Value::is_array) {
                choice_options(one_of)
            } else {
                enum_options(enum_)
            }?;
            let values = options.iter().map(option_value).collect();
            Some((Field::Choice { values }, options))
        }
        Some("array") => {
            let items = property.get("items").and_then(Value::as_object);
            let options = match items {
                Some(items) if items.get("type").and_then(Value::as_str) == Some("string") => {
                    enum_options(items.get("enum"))
                }
                Some(items) if items.get("type").is_none() => choice_options(items.get("anyOf")),
                _ => None,
            }?;
            let values: BTreeSet<String> = options.iter().map(option_value).collect();
            let min = property
                .get("minItems")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let max = property.get("maxItems").and_then(Value::as_u64);
            if max == Some(0) || max.is_some_and(|max| min > max) || min > values.len() as u64 {
                return None;
            }
            Some((Field::MultiChoice { values, min, max }, options))
        }
        Some("boolean") => Some((
            Field::Boolean,
            vec![
                option("true".into(), "Yes".into(), "true".into()),
                option("false".into(), "No".into(), "false".into()),
            ],
        )),
        Some(kind @ ("number" | "integer")) => Some((
            Field::Number {
                integer: kind == "integer",
            },
            vec![],
        )),
        _ => None,
    }
}

fn required_ids(schema: Option<&Map<String, Value>>) -> BTreeSet<String> {
    schema
        .and_then(|s| s.get("required"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Parse a strict decimal number or integer string (no hex/octal/binary prefixes, no
/// non-ASCII/underscore separators, and no fractional notation or rounding for integers).
fn parse_strict_decimal_str(raw: &str, integer: bool) -> Option<Number> {
    let text = raw.trim();
    let unsigned_part = text.strip_prefix('-').unwrap_or(text);
    if unsigned_part.is_empty()
        || unsigned_part.starts_with('+')
        || matches!(unsigned_part.get(..2), Some("0x" | "0X" | "0o" | "0O" | "0b" | "0B"))
    {
        return None;
    }
    if integer {
        if unsigned_part.bytes().all(|b| b.is_ascii_digit()) {
            return text.parse::<i64>().map(Number::from).ok().or_else(|| text.parse::<u64>().map(Number::from).ok());
        }
        let (mantissa, exp) = unsigned_part.split_once(['e', 'E'])?;
        let exp = exp.strip_prefix('+').unwrap_or(exp);
        if mantissa.is_empty() || exp.is_empty() || !mantissa.bytes().all(|b| b.is_ascii_digit()) || !exp.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let exp_u32: u32 = exp.parse().ok()?;
        let trimmed = mantissa.trim_start_matches('0');
        if trimmed.is_empty() {
            return Some(Number::from(0));
        }
        if exp_u32 == 0 {
            let signed = if text.starts_with('-') { format!("-{trimmed}") } else { trimmed.to_owned() };
            return signed.parse::<i64>().map(Number::from).ok()
                .or_else(|| (!text.starts_with('-')).then(|| trimmed.parse::<u64>().map(Number::from).ok()).flatten());
        }
        if trimmed.trim_end_matches('0').parse::<u64>().ok()? > 9_007_199_254_740_991 {
            return None;
        }
        let parsed = text.parse::<f64>().ok()?;
        if !parsed.is_finite() || parsed.fract() != 0.0 {
            return None;
        }
        return if parsed >= i64::MIN as f64 && parsed < i64::MAX as f64 {
            Some(Number::from(parsed as i64))
        } else {
            Number::from_f64(parsed)
        };
    }

    // Strict decimal floating-point grammar: `^-?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?$`.
    let (mantissa, exp_part) = match unsigned_part
        .find(['e', 'E'])
        .map(|idx| (&unsigned_part[..idx], Some(&unsigned_part[idx + 1..])))
    {
        Some((m, e)) => (m, e),
        None => (unsigned_part, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, frac)) => {
            !whole.is_empty()
                && !frac.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && frac.bytes().all(|b| b.is_ascii_digit())
        }
        None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
    };
    if !mantissa_ok {
        return None;
    }
    if let Some(exp) = exp_part {
        let exp_digits = exp
            .strip_prefix('+')
            .or_else(|| exp.strip_prefix('-'))
            .unwrap_or(exp);
        if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    if !text.contains(['.', 'e', 'E']) {
        if let Ok(value) = text.parse::<i64>() {
            return Some(Number::from(value));
        }
        if let Ok(value) = text.parse::<u64>() {
            return Some(Number::from(value));
        }
    }
    let parsed = text.parse::<f64>().ok()?;
    parsed
        .is_finite()
        .then(|| Number::from_f64(parsed))
        .flatten()
}

/// v1 `typedAnswer` for numbers (elicitationForm.ts:153-161): a strict decimal finite number,
/// and for integer fields only an exact whole integer with no hex/octal/binary prefixes or
/// fractional rounding.
fn number_answer(answer: &Value, integer: bool) -> Option<Number> {
    match answer {
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                return Some(number.clone());
            }
            let parsed = number.as_f64()?;
            if !parsed.is_finite() {
                return None;
            }
            if integer {
                // Only accept whole scientific-magnitude floats outside 64-bit integer range
                // (e.g. `1e20`); reject fractional JSON floats like `1.5` or `1.0`.
                if parsed.fract() == 0.0
                    && (parsed > u64::MAX as f64 || parsed < i64::MIN as f64)
                {
                    return Number::from_f64(parsed);
                }
                return None;
            }
            Number::from_f64(parsed)
        }
        Value::String(text) => parse_strict_decimal_str(text, integer),
        _ => None,
    }
}

fn typed_answer(field: &Field, answer: &Value) -> Option<Value> {
    match field {
        Field::Text {
            min_length,
            max_length,
        } => {
            let text = answer.as_str()?;
            let scalar_len = text.chars().count();
            if min_length.is_some_and(|min| scalar_len < min)
                || max_length.is_some_and(|max| scalar_len > max)
            {
                return None;
            }
            Some(Value::String(text.to_owned()))
        }
        Field::Boolean => match answer {
            Value::Bool(b) => Some(Value::Bool(*b)),
            Value::String(s) if s == "true" => Some(Value::Bool(true)),
            Value::String(s) if s == "false" => Some(Value::Bool(false)),
            _ => None,
        },
        Field::Number { integer } => number_answer(answer, *integer).map(Value::Number),
        Field::Choice { values } => answer
            .as_str()
            .filter(|s| values.contains(*s))
            .map(|s| Value::String(s.to_owned())),
        Field::MultiChoice { values, min, max } => {
            let list = answer.as_array()?;
            let mut selected: Vec<String> = Vec::new();
            for entry in list.iter().filter_map(Value::as_str) {
                if values.contains(entry) && !selected.iter().any(|s| s == entry) {
                    selected.push(entry.to_owned());
                }
            }
            if selected.is_empty() && !list.is_empty() {
                return None;
            }
            let count = selected.len() as u64;
            if count >= *min && max.is_none_or(|max| count <= max) {
                Some(Value::Array(
                    selected.into_iter().map(Value::String).collect(),
                ))
            } else {
                None
            }
        }
    }
}

/// N of a question id `q<N>`, or of its companion `q<N>_other` / `q<N>__other`.
fn question_number(id: &str) -> Option<u64> {
    let rest = id.strip_prefix('q')?;
    let digits = rest
        .strip_suffix("__other")
        .or_else(|| rest.strip_suffix("_other"))
        .unwrap_or(rest);
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
}

/// The form's fields as they are asked. An agent that writes a form from a sorted map sends `q10`
/// before `q2`: the numbered fields go in the order of their numbers, within the places numbered
/// fields hold, and every other field stays where it is.
fn ordered_properties(properties: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut ordered: Vec<(&String, &Value)> = properties.iter().collect();
    let places: Vec<usize> = (0..ordered.len())
        .filter(|place| question_number(ordered[*place].0).is_some())
        .collect();
    let mut numbered: Vec<_> = places.iter().map(|place| ordered[*place]).collect();
    numbered.sort_by_key(|(id, _)| question_number(id));
    for (place, field) in places.into_iter().zip(numbered) {
        ordered[place] = field;
    }
    ordered
}

/// v1 `parseElicitationForm` (elicitationForm.ts:222-309). None: the form cannot be asked.
pub fn parse_elicitation_form(
    requested_schema: &Value,
    message: &str,
    allow_other: bool,
) -> Option<ElicitationForm> {
    let schema = requested_schema.as_object();
    let required = required_ids(schema);
    let mut fields: Vec<(String, Field)> = Vec::new();
    let mut parsed: Vec<(String, Map<String, Value>, Vec<UserInputOption>)> = Vec::new();
    if let Some(properties) = schema
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
    {
        for (id, value) in ordered_properties(properties) {
            let property = value.as_object()?;
            let (field, options) = parse_field(property)?;
            // Question ids must survive the contract's trim to round-trip answers.
            if id.trim() != id || id.is_empty() {
                return None;
            }
            fields.push((id.clone(), field));
            parsed.push((id.clone(), property.clone(), options));
        }
    }
    let field_of = |id: &str| fields.iter().find(|(f, _)| f == id).map(|(_, f)| f);
    let mut companions = HashMap::new();
    for (id, field) in &fields {
        if !matches!(field, Field::Choice { .. } | Field::MultiChoice { .. }) {
            continue;
        }
        let companion = [format!("{id}__other"), format!("{id}_other")]
            .into_iter()
            .find(|candidate| {
                matches!(field_of(candidate), Some(Field::Text { .. }))
                    && !required.contains(candidate)
            });
        if let Some(companion) = companion {
            companions.insert(id.clone(), companion);
        }
    }
    let folded: BTreeSet<String> = companions.values().cloned().collect();
    let mut questions = Vec::new();
    for (id, property, options) in parsed {
        if folded.contains(&id) {
            continue;
        }
        let field = field_of(&id).cloned();
        let header = text(property.get("title"))
            .unwrap_or_else(|| format!("Question {}", questions.len() + 1));
        let question = text(property.get("description")).unwrap_or_else(|| message.to_owned());
        let free_text = matches!(field, Some(Field::Text { .. } | Field::Number { .. }))
            || companions.contains_key(&id)
            || (allow_other
                && matches!(field, Some(Field::Choice { .. }))
                && field_of(&format!("{id}__other")).is_none()
                && field_of(&format!("{id}_other")).is_none());
        let multi = matches!(field, Some(Field::MultiChoice { .. }));
        let required_flag = match &field {
            Some(Field::MultiChoice { min, .. }) if *min > 0 && required.contains(&id) => {
                Some(true)
            }
            Some(Field::MultiChoice { .. }) => None,
            _ if !required.contains(&id) => Some(false),
            _ => None,
        };
        questions.push(UserInputQuestion {
            id: id.clone(),
            header,
            question,
            options,
            multi_select: multi.then_some(true),
            allow_custom_answer: (!free_text).then_some(false),
            initial_answer: None,
            required: required_flag,
        });
    }
    let zero_field = fields.is_empty();
    if zero_field {
        let prompt = if message.trim().is_empty() {
            "Allow this request?".to_owned()
        } else {
            message.to_owned()
        };
        questions.push(UserInputQuestion {
            id: ZERO_FIELD_CONFIRM_ID.into(),
            header: "Confirm".into(),
            question: prompt,
            options: vec![
                option("Allow".into(), "Allow and continue".into(), "allow".into()),
                option("Deny".into(), "Decline this request".into(), "deny".into()),
            ],
            multi_select: None,
            allow_custom_answer: Some(false),
            initial_answer: None,
            required: Some(true),
        });
    }
    Some(ElicitationForm {
        questions,
        fields,
        required,
        companions,
        folded,
        allow_other,
        zero_field,
    })
}

impl ElicitationForm {
    /// True when the schema declared zero properties and renders as an Allow/Deny confirmation.
    pub fn is_zero_field(&self) -> bool {
        self.zero_field
    }

    /// Resolve a user's outcome and answers into the ACP `elicitation/create` response JSON.
    pub fn resolve_response(
        &self,
        outcome: goat2_contracts::RequestOutcome,
        answers: Option<&Map<String, Value>>,
    ) -> Value {
        use goat2_contracts::RequestOutcome;
        if self.zero_field {
            return match outcome {
                RequestOutcome::Accept => serde_json::json!({"action": "accept", "content": {}}),
                RequestOutcome::Decline => serde_json::json!({"action": "decline"}),
                RequestOutcome::Cancel => serde_json::json!({"action": "cancel"}),
                RequestOutcome::Answered => match answers
                    .and_then(|a| a.get(ZERO_FIELD_CONFIRM_ID))
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some("allow" | "accept") => {
                        serde_json::json!({"action": "accept", "content": {}})
                    }
                    Some("deny" | "decline") => serde_json::json!({"action": "decline"}),
                    _ => serde_json::json!({"action": "cancel"}),
                },
                _ => serde_json::json!({"action": "cancel"}),
            };
        }
        match outcome {
            RequestOutcome::Answered | RequestOutcome::Accept => {
                let empty = Map::new();
                match self.content(answers.unwrap_or(&empty)) {
                    Some(content) => serde_json::json!({"action": "accept", "content": content}),
                    None => serde_json::json!({"action": "cancel"}),
                }
            }
            RequestOutcome::Decline => serde_json::json!({"action": "decline"}),
            _ => serde_json::json!({"action": "cancel"}),
        }
    }

    /// v1 `content`: typed answers, or None when a required field has no valid answer or a
    /// non-blank optional text/number field violates schema constraints.
    pub fn content(&self, answers: &Map<String, Value>) -> Option<Map<String, Value>> {
        let mut out = Map::new();
        for (id, field) in &self.fields {
            if self.folded.contains(id) {
                continue;
            }
            let answer = answers.get(id);
            let companion = self.companions.get(id);
            if let (
                Field::Text {
                    min_length,
                    max_length,
                },
                Some(Value::String(text)),
            ) = (field, answer)
            {
                let scalar_len = text.chars().count();
                let below_min = min_length.is_some_and(|min| scalar_len < min);
                let above_max = max_length.is_some_and(|max| scalar_len > max);
                if below_min && !self.required.contains(id) && text.trim().is_empty() {
                    // Omit blank optional text values that violate `minLength`.
                    continue;
                }
                if below_min || above_max {
                    return None;
                }
                out.insert(id.clone(), Value::String(text.clone()));
                continue;
            }
            if let (Some(companion), Field::MultiChoice { values, min, max }) = (companion, field) {
                let items: Vec<&str> = match answer {
                    Some(Value::Array(arr)) => arr.iter().filter_map(Value::as_str).collect(),
                    Some(Value::String(s)) => vec![s.as_str()],
                    _ => Vec::new(),
                };
                let mut known = Vec::new();
                let mut custom = Vec::new();
                for item in items {
                    if values.iter().any(|a| a == item) {
                        if !known.iter().any(|k: &Value| k.as_str() == Some(item)) {
                            known.push(Value::String(item.to_owned()));
                        }
                    } else if !item.trim().is_empty() {
                        custom.push(item.trim().to_owned());
                    }
                }
                let total = (known.len() + usize::from(!custom.is_empty())) as u64;
                if total == 0 {
                    if self.required.contains(id) {
                        return None;
                    }
                    continue;
                }
                if total < *min || max.is_some_and(|limit| total > limit) {
                    if self.required.contains(id) {
                        return None;
                    }
                    continue;
                }
                if !known.is_empty() {
                    out.insert(id.clone(), Value::Array(known));
                }
                if !custom.is_empty() {
                    out.insert(companion.clone(), Value::String(custom.join(", ")));
                }
                continue;
            }
            let typed = answer.and_then(|a| typed_answer(field, a));
            if let Some(typed) = typed {
                out.insert(id.clone(), typed);
            } else if let (Some(companion), Some(Value::String(text))) = (companion, answer)
                && !text.trim().is_empty()
            {
                out.insert(companion.clone(), Value::String(text.clone()));
            } else if self.allow_other
                && matches!(field, Field::Choice { .. })
                && !self
                    .fields
                    .iter()
                    .any(|(f, _)| *f == format!("{id}__other") || *f == format!("{id}_other"))
                && answer
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            {
                out.insert(id.clone(), answer.cloned().unwrap_or(Value::Null));
            } else if self.required.contains(id)
                || (matches!(field, Field::Number { .. })
                    && answer.is_some_and(|a| {
                        !a.is_null() && a.as_str().is_none_or(|s| !s.trim().is_empty())
                    }))
            {
                return None;
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn choice_with_other_companion_folds() {
        let form = parse_elicitation_form(
            &json!({"type": "object", "properties": {
                "color": {"type": "string", "title": "Color", "enum": ["red", "blue"]},
                "color__other": {"type": "string"},
                "count": {"type": "integer"}
            }, "required": ["count"]}),
            "Pick",
            false,
        )
        .unwrap();
        assert_eq!(form.questions.len(), 2);
        assert_eq!(form.questions[0].header, "Color");
        assert_eq!(form.questions[0].required, Some(false));
        let content = form
            .content(json!({"color": "green", "count": "3"}).as_object().unwrap())
            .unwrap();
        assert_eq!(content.get("color__other"), Some(&json!("green")));
        assert_eq!(content.get("count"), Some(&json!(3)));
        assert!(
            form.content(json!({"color": "red"}).as_object().unwrap())
                .is_none()
        );
    }

    /// An agent that writes its form from a sorted map sends q10 before q2. The questions are asked
    /// in the order of their numbers, companions still fold, and other fields keep their places.
    #[test]
    fn numbered_questions_are_asked_in_the_order_of_their_numbers() {
        let ids = |schema: Value| -> Vec<String> {
            parse_elicitation_form(&schema, "m", false)
                .unwrap()
                .questions
                .into_iter()
                .map(|q| q.id)
                .collect()
        };
        let mut properties = Map::new();
        for id in [
            "q1",
            "q10",
            "q10_other",
            "q11",
            "q11__other",
            "q2",
            "q2_other",
            "q9",
        ] {
            let field = if id.ends_with("other") {
                json!({"type": "string"})
            } else {
                json!({"type": "string", "enum": ["a", "b"]})
            };
            properties.insert(id.into(), field);
        }
        assert_eq!(
            ids(json!({ "properties": properties })),
            ["q1", "q2", "q9", "q10", "q11"]
        );
        let form =
            parse_elicitation_form(&json!({ "properties": properties }), "m", false).unwrap();
        assert_eq!(form.questions[3].header, "Question 4");
        let content = form
            .content(json!({"q10": "mine", "q11": "b"}).as_object().unwrap())
            .unwrap();
        assert_eq!(content.get("q10_other"), Some(&json!("mine")));
        assert_eq!(content.get("q11"), Some(&json!("b")));

        let text = json!({"type": "string"});
        assert_eq!(
            ids(json!({"properties": {
                "zebra": text, "q10": text, "name": text, "q2": text, "quota": text, "q": text, "q1x": text
            }})),
            ["zebra", "q2", "name", "q10", "quota", "q", "q1x"]
        );
    }

    #[test]
    fn unaskable_form_is_declined() {
        assert!(
            parse_elicitation_form(
                &json!({"properties": {"x": {"type": "object"}}}),
                "m",
                false
            )
            .is_none()
        );
    }

    #[test]
    fn multi_select_respects_counts() {
        let form = parse_elicitation_form(
            &json!({"properties": {"tags": {"type": "array", "minItems": 1, "items": {"anyOf": [{"const": "a", "title": "A"}, {"const": "b", "title": "B"}]}}}, "required": ["tags"]}),
            "m",
            false,
        )
        .unwrap();
        assert_eq!(form.questions[0].multi_select, Some(true));
        assert_eq!(form.questions[0].required, Some(true));
        assert!(
            form.content(json!({"tags": []}).as_object().unwrap())
                .is_none()
        );
        assert_eq!(
            form.content(json!({"tags": ["b", "zz"]}).as_object().unwrap())
                .unwrap()["tags"],
            json!(["b"])
        );
    }

    /// Final review finding 15 (v1 elicitationForm.ts:153-161): an integer answer keeps its value;
    /// it is never clamped to another number.
    #[test]
    fn large_integers_keep_their_value() {
        let form = parse_elicitation_form(
            &json!({"properties": {"n": {"type": "integer", "title": "N"}}, "required": ["n"]}),
            "m",
            false,
        )
        .unwrap();
        let content = |answer: Value| {
            form.content(json!({ "n": answer }).as_object().unwrap())
                .map(|c| c["n"].clone())
        };
        assert_eq!(content(json!("1e20")), Some(json!(1e20)));
        assert_eq!(content(json!(1e20)), Some(json!(1e20)));
        assert_eq!(
            content(json!("9007199254740993")),
            Some(json!(9_007_199_254_740_993_i64))
        );
        assert_eq!(content(json!(u64::MAX)), Some(json!(u64::MAX)));
        assert_eq!(content(json!("-12")), Some(json!(-12)));
        assert_eq!(content(json!("1.5")), None);
    }

    /// T3Code #48427: `oneOf` / `anyOf` choices with colliding titles get distinct quoted labels.
    #[test]
    fn choice_options_disambiguate_colliding_titles() {
        let form = parse_elicitation_form(
            &json!({
                "properties": {
                    "target": {
                        "type": "string",
                        "title": "Target",
                        "oneOf": [
                            {"const": "dev-a", "title": "Default"},
                            {"const": "dev-b", "title": "Default"},
                            {"const": "prod", "title": "Production"}
                        ]
                    }
                },
                "required": ["target"]
            }),
            "Pick",
            false,
        )
        .unwrap();
        let labels: Vec<&str> = form.questions[0]
            .options
            .iter()
            .map(|o| o.label.as_str())
            .collect();
        assert_eq!(labels, vec!["\"dev-a\"", "\"dev-b\"", "Production"]);
    }

    #[test]
    fn required_choice_and_multichoice_fold_other_companions() {
        let form = parse_elicitation_form(
            &json!({
                "type": "object",
                "properties": {
                    "q1": {
                        "type": "string",
                        "title": "Mode",
                        "oneOf": [
                            {"const": "1", "title": "Fast"},
                            {"const": "2", "title": "Thorough"}
                        ]
                    },
                    "q1_other": {"type": "string", "title": "Other"},
                    "q2": {
                        "type": "array",
                        "title": "Targets",
                        "items": {
                            "anyOf": [
                                {"const": "a", "title": "Web"},
                                {"const": "b", "title": "Mobile"}
                            ]
                        }
                    },
                    "q2_other": {"type": "string", "title": "Other"}
                },
                "required": ["q1", "q2"]
            }),
            "Pick",
            false,
        )
        .unwrap();
        assert_eq!(form.questions.len(), 2, "q1_other and q2_other must fold");
        assert_eq!(form.questions[0].allow_custom_answer, None);
        assert_eq!(form.questions[1].allow_custom_answer, None);

        // Blank custom text for required q1 must be rejected.
        assert_eq!(
            form.content(json!({"q1": "   ", "q2": ["a"]}).as_object().unwrap()),
            None
        );
        // Custom text for required q1 + mixed known & custom for q2 both survive.
        let content = form
            .content(
                json!({"q1": "Custom mode", "q2": ["a", "Desktop"]})
                    .as_object()
                    .unwrap(),
            )
            .expect("valid mixed answer");
        assert_eq!(content.get("q1"), None);
        assert_eq!(content.get("q1_other"), Some(&json!("Custom mode")));
        assert_eq!(content.get("q2"), Some(&json!(["a"])));
        assert_eq!(content.get("q2_other"), Some(&json!("Desktop")));

        // Custom-only array on required MultiChoice also succeeds.
        let custom_only = form
            .content(json!({"q1": "1", "q2": ["Desktop"]}).as_object().unwrap())
            .expect("custom-only multi answer");
        assert_eq!(custom_only.get("q1"), Some(&json!("1")));
        assert_eq!(custom_only.get("q2"), None);
        assert_eq!(custom_only.get("q2_other"), Some(&json!("Desktop")));
    }

    #[test]
    fn strict_elicitation_zero_field_unicode_scalar_decimal_and_blank_optional() {
        use goat2_contracts::RequestOutcome;
        let zero = parse_elicitation_form(&json!({"type": "object", "properties": {}}), "Approve?", false).expect("zero");
        assert!(zero.is_zero_field() && zero.questions[0].options[0].label == "Allow" && zero.questions[0].options[1].label == "Deny");
        assert_eq!(zero.resolve_response(RequestOutcome::Accept, None), json!({"action": "accept", "content": {}}));
        assert_eq!(zero.resolve_response(RequestOutcome::Answered, json!({"__confirm": "allow"}).as_object()), json!({"action": "accept", "content": {}}));
        assert_eq!(zero.resolve_response(RequestOutcome::Answered, json!({"__confirm": "deny"}).as_object()), json!({"action": "decline"}));
        assert_eq!(zero.resolve_response(RequestOutcome::Answered, None), json!({"action": "cancel"}));
        assert_eq!(zero.resolve_response(RequestOutcome::Decline, None), json!({"action": "decline"}));
        assert_eq!(zero.resolve_response(RequestOutcome::Cancel, None), json!({"action": "cancel"}));

        let form = parse_elicitation_form(
            &json!({"type": "object", "properties": {
                "tag": {"type": "string", "minLength": 2, "maxLength": 2},
                "note": {"type": "string", "minLength": 5},
                "count": {"type": "integer"},
                "ratio": {"type": "number"}
            }, "required": ["tag", "count"]}),
            "Fill",
            false,
        ).expect("form");
        let ok = form.content(json!({"tag": "🔥🎉", "note": "  ", "count": "42", "ratio": "2.75"}).as_object().unwrap()).expect("ok");
        assert_eq!(ok.get("tag"), Some(&json!("🔥🎉")));
        assert!(ok.get("note").is_none());
        assert_eq!(ok.get("count"), Some(&json!(42)));
        assert_eq!(ok.get("ratio"), Some(&json!(2.75)));
        assert!(form.content(json!({"tag": "🔥🎉✨", "count": "1"}).as_object().unwrap()).is_none());
        assert!(form.content(json!({"tag": "ab", "note": "hi", "count": "1"}).as_object().unwrap()).is_none());
        for bad_int in ["0x10", "0o10", "0b10", "1.0", "1.5", "1.00000000000000001", "9007199254740993e1"] {
            assert!(form.content(json!({"tag": "ab", "count": bad_int}).as_object().unwrap()).is_none(), "{bad_int}");
        }
        for bad_num in ["0x10", "0o77", "0b101", "NaN", "Infinity"] {
            assert!(form.content(json!({"tag": "ab", "count": "1", "ratio": bad_num}).as_object().unwrap()).is_none(), "{bad_num}");
        }
    }
}
