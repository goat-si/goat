//! Cursor extension requests and notifications, using the shared Grok request/event pattern.
use goat2_contracts::{UserInputOption, UserInputQuestion};
use goat2_engine_acp::{FlavorEvent, flavor::ExtRequest};
use serde_json::{Map, Value, json};

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
}

/// Build Cursor's answered envelope: one `{questionId, selectedOptionIds, freeformText?}` entry per
/// answered question, in question order (`AskQuestionResult.Answer` in `@cursor/sdk` 1.5.7:
/// `question_id`, `selected_option_ids`, `freeform_text`). GOAT may return labels, so they are
/// translated back to option ids; text that names no option is what the user typed and travels as
/// `freeformText` instead of being dropped.
fn answer(questions: &[UserInputQuestion], answers: Option<&Map<String, Value>>) -> Value {
    let Some(answers) = answers else {
        return json!({"outcome":{"outcome":"cancelled"}});
    };
    let mut result = Vec::new();
    for question in questions {
        let Some(value) = answers.get(&question.id) else {
            continue;
        };
        let values: Vec<&str> = match value {
            Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
            Value::String(s) => vec![s.as_str()],
            _ => Vec::new(),
        };
        let mut ids: Vec<String> = Vec::new();
        let mut typed: Vec<&str> = Vec::new();
        for value in values {
            // An option id wins over another option's label that happens to equal it.
            let picked = question
                .options
                .iter()
                .find(|option| option.value.as_deref() == Some(value))
                .or_else(|| question.options.iter().find(|option| option.label == value));
            match picked {
                Some(option) => {
                    ids.push(option.value.clone().unwrap_or_else(|| option.label.clone()));
                }
                None if !value.trim().is_empty() => typed.push(value),
                None => {}
            }
        }
        let mut entry = Map::new();
        entry.insert("questionId".into(), json!(question.id));
        entry.insert("selectedOptionIds".into(), json!(ids));
        if !typed.is_empty() {
            entry.insert("freeformText".into(), json!(typed.join("\n")));
        }
        result.push(Value::Object(entry));
    }
    json!({"outcome":{"outcome":"answered", "answers":result}})
}

pub(crate) fn request(method: &str, params: &Value) -> ExtRequest {
    match method {
        "cursor/create_plan" => ExtRequest::CapturePlan {
            markdown: text(params, &["plan", "markdown", "content"]).map(str::to_owned),
            fallback: "Cursor proposed a plan.".into(),
            response: json!({"outcome":{"outcome":"accepted"}}),
        },
        "cursor/ask_question" => {
            let source = params
                .get("questions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![params.clone()]);
            let questions: Vec<UserInputQuestion> = source
                .iter()
                .enumerate()
                .map(|(index, question)| {
                    let id = text(question, &["id"])
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("question-{index}"));
                    let prompt = text(question, &["prompt", "question", "text"])
                        .unwrap_or("Cursor has a question");
                    let options = question
                        .get("options")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|option| {
                            let label = text(option, &["label", "text", "id"])
                                .or_else(|| option.as_str())?;
                            Some(UserInputOption {
                                label: label.to_owned(),
                                description: text(option, &["description"])
                                    .unwrap_or("")
                                    .to_owned(),
                                value: Some(
                                    text(option, &["id", "value"]).unwrap_or(label).to_owned(),
                                ),
                                preview: None,
                            })
                        })
                        .collect();
                    UserInputQuestion {
                        id,
                        header: "Question".into(),
                        question: prompt.into(),
                        options,
                        multi_select: question.get("allowMultiple").and_then(Value::as_bool),
                        allow_custom_answer: None,
                        initial_answer: None,
                        required: None,
                    }
                })
                .collect();
            let summary = questions
                .first()
                .map(|q| q.question.clone())
                .unwrap_or_else(|| "Cursor has a question".into());
            let native_id = text(params, &["toolCallId", "requestId", "id"])
                .unwrap_or("cursor-question")
                .to_owned();
            let answer_questions = questions.clone();
            ExtRequest::AskUser {
                native_id,
                summary,
                questions,
                answer: Box::new(move |answers| answer(&answer_questions, answers)),
            }
        }
        _ if method.starts_with("cursor/") => ExtRequest::Respond(json!({})),
        _ => ExtRequest::Unhandled,
    }
}

pub(crate) fn notification(method: &str, params: &Value) -> Vec<FlavorEvent> {
    if method != "cursor/update_todos" {
        return Vec::new();
    }
    let Some(todos) = params
        .get("todos")
        .or_else(|| params.get("entries"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let entries: Vec<Value> = todos
        .iter()
        .filter_map(|todo| {
            let content = text(todo, &["content", "text", "title"]).or_else(|| todo.as_str())?;
            let status = match text(todo, &["status"]).unwrap_or("pending") {
                "completed" | "done" => "completed",
                "in_progress" | "inProgress" | "running" => "in_progress",
                _ => "pending",
            };
            let priority = match text(todo, &["priority"]).unwrap_or("medium") {
                "high" => "high",
                "low" => "low",
                _ => "medium",
            };
            Some(json!({"content":content,"status":status,"priority":priority}))
        })
        .collect();
    let mut update = json!({"update":{"sessionUpdate":"plan","entries":entries}});
    if let Some(session) = params.get("sessionId") {
        update["sessionId"] = session.clone();
    }
    vec![FlavorEvent::SessionUpdate(update)]
}

#[cfg(test)]
#[path = "ext_tests.rs"]
mod tests;
