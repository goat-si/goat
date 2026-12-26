//! OpenCode 2 form conversion.

use goat2_contracts::{UserInputOption, UserInputQuestion};
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Form {
    pub id: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub fields: Vec<Field>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Field {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub options: Vec<OptionEntry>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub when: Vec<Value>,
    #[serde(default)]
    pub custom: bool,
    #[serde(default)]
    pub required: bool,
    pub min_items: Option<u64>,
}

#[derive(Deserialize)]
pub(super) struct OptionEntry {
    pub value: String,
    pub label: Option<String>,
    pub description: Option<String>,
}

impl OptionEntry {
    fn shown_label(&self) -> String {
        text(self.label.as_deref(), &text(Some(&self.value), "Option"))
    }
}

fn choice(label: &str, value: &str) -> UserInputOption {
    UserInputOption {
        description: label.into(),
        label: label.into(),
        value: Some(value.into()),
        preview: None,
    }
}

fn text(value: Option<&str>, fallback: &str) -> String {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

/// Port of `apps/engine-helper/src/engines/opencode2/forms.ts:9-28`.
pub(super) fn questions(form: &Form) -> Result<Vec<UserInputQuestion>, String> {
    form.fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            if field.kind == "external" {
                return Err("a link to open".into());
            }
            if !matches!(
                field.kind.as_str(),
                "string" | "multiselect" | "select" | "boolean" | "number" | "integer"
            ) {
                return Err(format!("a {} value", field.kind));
            }
            if field.hidden {
                return Err("a hidden field".into());
            }
            if !field.when.is_empty() {
                return Err("a field that depends on another".into());
            }
            if field.kind == "select" && field.options.is_empty() && !field.custom {
                return Err("a choice without options".into());
            }
            let header = text(field.title.as_deref(), &format!("Question {}", index + 1));
            let options = match field.kind.as_str() {
                "boolean" => vec![choice("Yes", "true"), choice("No", "false")],
                "number" | "integer" => Vec::new(),
                _ => field
                    .options
                    .iter()
                    .map(|option| {
                        let label = option.shown_label();
                        UserInputOption {
                            description: text(option.description.as_deref(), &label),
                            label,
                            value: Some(option.value.clone()),
                            preview: None,
                        }
                    })
                    .collect(),
            };
            let allow_custom = match field.kind.as_str() {
                "boolean" => false,
                "number" | "integer" => true,
                _ => field.custom || options.is_empty(),
            };
            Ok(UserInputQuestion {
                id: field.key.clone(),
                question: text(field.description.as_deref(), &header),
                header,
                multi_select: Some(field.kind == "multiselect"),
                allow_custom_answer: Some(allow_custom),
                initial_answer: None,
                required: (field.required
                    || (field.kind == "multiselect" && field.min_items.unwrap_or(0) > 0))
                    .then_some(true),
                options,
            })
        })
        .collect()
}

/// The one answer of a field that takes one. None when it was left out.
fn single(raw: Option<&Value>) -> Result<Option<&Value>, String> {
    let value = match raw {
        Some(Value::Array(values)) if values.len() > 1 => {
            return Err("more than one answer to a question that takes one".into());
        }
        Some(Value::Array(values)) => values.first(),
        other => other,
    };
    Ok(value.filter(|value| {
        !value.is_null() && value.as_str().is_none_or(|text| !text.trim().is_empty())
    }))
}

/// A select answer as the option's own value: the apps send the value, or the label they show.
fn select_answer(field: &Field, answer: &Value) -> Result<Value, String> {
    let answer = answer
        .as_str()
        .ok_or_else(|| "a choice that is not text".to_owned())?;
    field
        .options
        .iter()
        .find(|option| option.value == answer)
        .or_else(|| {
            field
                .options
                .iter()
                .find(|option| option.shown_label() == answer.trim())
        })
        .map(|option| json!(option.value))
        .or_else(|| field.custom.then(|| json!(answer)))
        .ok_or_else(|| "a choice that is not one of its options".to_owned())
}

fn boolean_answer(answer: &Value) -> Result<Value, String> {
    let said = match answer {
        Value::Bool(value) => Some(*value),
        Value::String(text) => match text.trim().to_lowercase().as_str() {
            "true" | "yes" => Some(true),
            "false" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    };
    said.map(Value::Bool)
        .ok_or_else(|| "an answer that is neither yes nor no".to_owned())
}

/// A finite JSON number. A whole number keeps its digits.
fn number_answer(answer: &Value) -> Result<Value, String> {
    let number = match answer {
        Value::Number(number) => Some(json!(number)),
        Value::String(text) => {
            let text = text.trim();
            match text.parse::<i64>() {
                Ok(whole) => Some(json!(whole)),
                Err(_) => text
                    .parse::<f64>()
                    .ok()
                    .filter(|number| number.is_finite())
                    .map(|number| json!(number)),
            }
        }
        _ => None,
    };
    number.ok_or_else(|| "an answer that is not a finite number".to_owned())
}

/// A number without a fraction, as JavaScript counts them: "3.0" is one.
fn integer_answer(answer: &Value) -> Result<Value, String> {
    const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
    let number = number_answer(answer)?;
    if number.is_i64() || number.is_u64() {
        return Ok(number);
    }
    number
        .as_f64()
        .filter(|number| number.fract() == 0.0 && number.abs() <= MAX_SAFE)
        .map(|number| json!(number as i64))
        .ok_or_else(|| "an answer that is not a whole number".to_owned())
}

/// The answer of a "string" field (one text) or a "multiselect" field (a list of texts).
fn text_answers(field: &Field, raw: Option<&Value>, result: &mut Map<String, Value>) {
    let values: Vec<&str> = match raw {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .collect(),
        Some(Value::String(value)) if !value.trim().is_empty() => vec![value],
        _ => Vec::new(),
    };
    if field.kind == "multiselect" && (raw.is_some_and(Value::is_array) || !values.is_empty()) {
        result.insert(field.key.clone(), json!(values));
    } else if !values.is_empty() {
        result.insert(field.key.clone(), json!(values.join(", ")));
    }
}

/// Port of `apps/engine-helper/src/engines/opencode2/forms.ts:30-40`, and the fields with one typed answer.
pub(super) fn answer(
    form: &Form,
    answers: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    questions(form)?;
    let mut result = Map::new();
    for field in &form.fields {
        let raw = answers.get(&field.key);
        let typed = match field.kind.as_str() {
            "select" => single(raw)?.map(|answer| select_answer(field, answer)),
            "boolean" => single(raw)?.map(boolean_answer),
            "number" => single(raw)?.map(number_answer),
            "integer" => single(raw)?.map(integer_answer),
            _ => {
                text_answers(field, raw, &mut result);
                None
            }
        };
        if let Some(value) = typed {
            result.insert(field.key.clone(), value?);
        }
    }
    Ok(result)
}

/// Port of `apps/engine-helper/src/engines/opencode2/forms.ts:42-50`.
pub(super) fn reply(
    form: &Form,
    outcome: &str,
    answers: Option<&Map<String, Value>>,
    response_text: Option<&str>,
) -> Result<Value, String> {
    if outcome == "cancel" || outcome == "decline" {
        return Ok(json!({"type":"cancel","sessionID":form.session_id,"formID":form.id}));
    }
    if outcome != "answered" && outcome != "accept" {
        return Err("OpenCode form requires an answer or cancellation".into());
    }
    let fallback = form.fields.first().and_then(|field| {
        response_text.map(|text| Map::from_iter([(field.key.clone(), json!(text))]))
    });
    let answers = answers
        .or(fallback.as_ref())
        .ok_or_else(|| "OpenCode form requires answers".to_owned())?;
    let answer =
        answer(form, answers).map_err(|reason| format!("OpenCode form contains {reason}"))?;
    Ok(json!({"type":"reply","sessionID":form.session_id,"formID":form.id,"answer":answer}))
}

#[cfg(test)]
#[path = "forms_tests.rs"]
mod tests;
