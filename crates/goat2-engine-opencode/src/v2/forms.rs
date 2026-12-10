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
            if field.kind != "string" && field.kind != "multiselect" {
                return Err(format!("a {} value", field.kind));
            }
            if field.hidden {
                return Err("a hidden field".into());
            }
            if !field.when.is_empty() {
                return Err("a field that depends on another".into());
            }
            let header = text(field.title.as_deref(), &format!("Question {}", index + 1));
            let options = field
                .options
                .iter()
                .map(|option| {
                    let label = text(
                        option.label.as_deref(),
                        &text(Some(&option.value), "Option"),
                    );
                    UserInputOption {
                        description: text(option.description.as_deref(), &label),
                        label,
                        value: Some(option.value.clone()),
                        preview: None,
                    }
                })
                .collect::<Vec<_>>();
            Ok(UserInputQuestion {
                id: field.key.clone(),
                question: text(field.description.as_deref(), &header),
                header,
                multi_select: Some(field.kind == "multiselect"),
                allow_custom_answer: Some(field.custom || options.is_empty()),
                initial_answer: None,
                required: (field.required
                    || (field.kind == "multiselect" && field.min_items.unwrap_or(0) > 0))
                    .then_some(true),
                options,
            })
        })
        .collect()
}

/// Port of `apps/engine-helper/src/engines/opencode2/forms.ts:30-40`.
pub(super) fn answer(
    form: &Form,
    answers: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    questions(form)?;
    let mut result = Map::new();
    for field in &form.fields {
        let raw = answers.get(&field.key);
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
